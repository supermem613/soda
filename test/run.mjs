// Cross-platform test runner — expands globs and runs each file under node:test.
// Sandboxes HOME/USERPROFILE to a tmpdir so tests cannot read the developer's
// real ~/.soda/ state, mirroring CI exactly. Set SODA_TEST_REAL_HOME=1 to opt out.
//
// Avoids `node --test` worker subprocesses. Uses one process per file, plus
// bounded file-level parallelism. Reports slow files, slow tests, skips, budget
// violations, and writes a JSON report artifact for trend tracking.
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir, cpus } from "node:os";
import { dirname, join } from "node:path";
import { minimatch } from "minimatch";
import { spawn } from "node:child_process";

const DEFAULT_PATTERN = "test/**/*.test.ts";
const DEFAULT_REPORT = "test-results/soda-tests.json";
const DEFAULT_BUDGETS = "test/perf-budgets.json";
const PAL_MANIFEST = "test/pal-manifest.json";

/**
 * Resolve the active PAL and the file filter it implies. On the memory PAL the
 * harness routes git through the in-memory backend, so only PAL-independent
 * suites (unit, golden) and the e2e scenarios proven memory-clean in
 * test/pal-manifest.json may run. Every other e2e scenario is real-required and
 * runs only on the production PAL. The production PAL runs everything.
 */
function resolvePalFilter() {
  const pal = process.env.SODA_TEST_PAL === "memory" ? "memory" : "production";
  if (pal === "production") {
    return { pal, accepts: () => true };
  }
  let memoryOkE2e = new Set();
  try {
    const manifest = JSON.parse(readFileSync(PAL_MANIFEST, "utf8"));
    memoryOkE2e = new Set(manifest.memoryOkE2e ?? []);
  } catch (err) {
    if (!(err && err.code === "ENOENT")) {
      throw err;
    }
  }
  const accepts = (file) => {
    const f = file.split("\\").join("/");
    if (f.startsWith("test/e2e/")) {
      return memoryOkE2e.has(f);
    }
    // Golden scenarios validate byte-exact output against real git through the
    // harness, so they are production-only. Only unit suites are PAL-independent.
    return f.startsWith("test/unit/");
  };
  return { pal, accepts };
}

function usage() {
  console.log(`Usage: node test/run.mjs [options] [glob...]

Options:
  --fail-fast                 Stop scheduling new files after the first failing file
  --corpus <name>             Run a named corpus from test/pal-manifest.json
                              (memoryOk | dual | realRequired) instead of a glob
  --pal <name>                Force the PAL (production | memory). Overrides the
                              SODA_TEST_PAL env var for this run and its children
  --name <pattern>            Run tests whose names match the node:test pattern
  --slow-threshold <ms>       Override the slow-test reporting threshold
  --concurrency <n>           Override file-level concurrency
  --report <path>             Write JSON report path (default: ${DEFAULT_REPORT})
  --budgets <path>            Read perf budget JSON path (default: ${DEFAULT_BUDGETS})
  --help                      Show this help
`);
}

function parseArgs(argv) {
  const opts = {
    budgetsPath: DEFAULT_BUDGETS,
    concurrency: null,
    corpus: null,
    failFast: false,
    namePattern: null,
    pal: null,
    patterns: [],
    reportPath: DEFAULT_REPORT,
    slowThresholdMs: null,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const valueAfterEquals = arg.includes("=") ? arg.slice(arg.indexOf("=") + 1) : null;
    const key = arg.includes("=") ? arg.slice(0, arg.indexOf("=")) : arg;

    if (key === "--help" || key === "-h") {
      usage();
      process.exit(0);
    } else if (key === "--fail-fast") {
      opts.failFast = true;
    } else if (key === "--corpus") {
      opts.corpus = valueAfterEquals ?? argv[++i];
    } else if (key === "--pal") {
      opts.pal = valueAfterEquals ?? argv[++i];
    } else if (key === "--name") {
      opts.namePattern = valueAfterEquals ?? argv[++i];
    } else if (key === "--slow-threshold") {
      opts.slowThresholdMs = Number(valueAfterEquals ?? argv[++i]);
    } else if (key === "--concurrency") {
      opts.concurrency = Number(valueAfterEquals ?? argv[++i]);
    } else if (key === "--report") {
      opts.reportPath = valueAfterEquals ?? argv[++i];
    } else if (key === "--budgets") {
      opts.budgetsPath = valueAfterEquals ?? argv[++i];
    } else if (arg.startsWith("--")) {
      console.error(`Unknown option: ${arg}`);
      usage();
      process.exit(2);
    } else {
      opts.patterns.push(arg);
    }
  }

  if (!opts.namePattern && process.env.SODA_TEST_NAME) {
    opts.namePattern = process.env.SODA_TEST_NAME;
  }
  if (opts.patterns.length === 0) {
    opts.patterns.push(DEFAULT_PATTERN);
  }
  return opts;
}

function discoverFiles(patterns) {
  const files = new Set();
  for (const pattern of patterns) {
    const baseDir = pattern.split(/[/\\]/)[0] || ".";
    for (const f of readdirSync(baseDir, { recursive: true })) {
      const normalized = join(baseDir, f).split("\\").join("/");
      if (minimatch(normalized, pattern)) {
        files.add(normalized);
      }
    }
  }
  return [...files].sort();
}

function loadBudgets(path) {
  try {
    const parsed = JSON.parse(readFileSync(path, "utf8"));
    return {
      defaultTestMs: Number(parsed.defaultTestMs ?? 120_000),
      slowThresholdMs: Number(parsed.slowThresholdMs ?? 10_000),
      tests: Array.isArray(parsed.tests) ? parsed.tests : [],
    };
  } catch (err) {
    if (err && err.code === "ENOENT") {
      return { defaultTestMs: 120_000, slowThresholdMs: 10_000, tests: [] };
    }
    throw err;
  }
}

function defaultConcurrency(patterns) {
  const cpuLimit = Math.min(cpus().length, 8);
  const isE2eOnly = patterns.every((p) => p.split("\\").join("/").startsWith("test/e2e/"));
  const raw = process.env.SODA_TEST_CONCURRENCY
    ?? (isE2eOnly ? process.env.SODA_TEST_E2E_CONCURRENCY : undefined)
    ?? String(cpuLimit);
  const parsed = Number(raw);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : cpuLimit;
}

function parseTapTestTimings(stdout, file) {
  const testTimings = [];
  let current = null;
  for (const line of stdout.split(/\r?\n/)) {
    const result = line.match(/^\s*(ok|not ok)\s+\d+\s+-\s+(.+?)(?:\s+#\s+SKIP\b.*)?$/);
    if (result) {
      current = {
        file,
        name: result[2].trim(),
        durationMs: Number.NaN,
        status: result[1] === "not ok" ? "fail" : line.includes("# SKIP") ? "skip" : "pass",
        type: "",
      };
      continue;
    }

    if (!current) {
      continue;
    }

    const duration = line.match(/^\s*duration_ms:\s*([0-9.]+)/);
    if (duration) {
      current.durationMs = Number(duration[1]);
      continue;
    }

    const type = line.match(/^\s*type:\s*'([^']+)'/);
    if (type) {
      current.type = type[1];
      if (current.type === "test" && Number.isFinite(current.durationMs)) {
        testTimings.push({
          file: current.file,
          name: current.name,
          durationMs: current.durationMs,
          status: current.status,
        });
      }
      current = null;
    }
  }
  return testTimings;
}

function budgetFor(test, budgets) {
  let maxMs = budgets.defaultTestMs;
  for (const rule of budgets.tests) {
    if (rule.file && !(rule.file === test.file || minimatch(test.file, rule.file))) {
      continue;
    }
    if (rule.name && rule.name !== test.name) {
      continue;
    }
    if (rule.nameIncludes && !test.name.includes(rule.nameIncludes)) {
      continue;
    }
    maxMs = Number(rule.maxMs);
  }
  return maxMs;
}

/** Run one file as a child process; resolve with parsed totals. */
function runFile(file, opts, env) {
  return new Promise((resolve) => {
    const startedAt = Date.now();
    const args = ["--import", "tsx", "--test-reporter=tap", nodeTestConcurrencyFlag(file)];
    if (opts.namePattern) {
      args.push("--test-name-pattern", opts.namePattern);
    }
    args.push(file);

    const child = spawn(process.execPath, args, { env, stdio: ["ignore", "pipe", "inherit"] });
    let stdout = "";
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
    });
    child.on("close", (code) => {
      const tests = parseInt((stdout.match(/^# tests (\d+)/m) ?? [])[1] ?? "0", 10);
      const pass = parseInt((stdout.match(/^# pass (\d+)/m) ?? [])[1] ?? "0", 10);
      const fail = parseInt((stdout.match(/^# fail (\d+)/m) ?? [])[1] ?? "0", 10);
      const skipped = parseInt((stdout.match(/^# skipped (\d+)/m) ?? [])[1] ?? "0", 10);
      resolve({
        file,
        stdout,
        code,
        tests,
        pass,
        fail,
        skipped,
        testTimings: parseTapTestTimings(stdout, file),
        durationMs: Date.now() - startedAt,
      });
    });
  });
}

function nodeTestConcurrencyFlag(file) {
  const normalized = file.split("\\").join("/");
  return normalized.startsWith("test/e2e/") ? "--test-concurrency=false" : "--test-concurrency=true";
}

function writeReport(reportPath, report) {
  mkdirSync(dirname(reportPath), { recursive: true });
  writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`, "utf8");
}

function printSection(title, rows) {
  if (rows.length === 0) {
    return;
  }
  console.log(`# ${title}`);
  for (const row of rows) {
    console.log(row);
  }
}

/**
 * Resolve an explicit corpus from the PAL manifest. Lets CI run exactly the
 * curated dual or real-required file lists without encoding paths in the
 * workflow. Returns null when no --corpus was requested.
 */
function resolveCorpus(name) {
  if (!name) {
    return null;
  }
  const keyByName = { memoryOk: "memoryOkE2e", dual: "dual", realRequired: "realRequiredCorpus" };
  const key = keyByName[name];
  if (!key) {
    console.error(`Unknown corpus '${name}'. Expected one of: ${Object.keys(keyByName).join(", ")}`);
    process.exit(2);
  }
  const manifest = JSON.parse(readFileSync(PAL_MANIFEST, "utf8"));
  return manifest[key] ?? [];
}

const opts = parseArgs(process.argv.slice(2));
if (opts.pal) {
  // Make --pal authoritative for this process and every per-file child it
  // spawns (the harness reads SODA_TEST_PAL at import time in each child).
  process.env.SODA_TEST_PAL = opts.pal === "memory" ? "memory" : "production";
}
const budgets = loadBudgets(opts.budgetsPath);
const palFilter = resolvePalFilter();
const corpus = resolveCorpus(opts.corpus);
const allFiles = (corpus ?? discoverFiles(opts.patterns)).filter(palFilter.accepts);

if (allFiles.length === 0) {
  console.error(`No test files found matching: ${opts.corpus ? `corpus ${opts.corpus}` : opts.patterns.join(", ")}`);
  process.exit(1);
}

const sandboxHome = process.env.SODA_TEST_REAL_HOME
  ? null
  : mkdtempSync(join(tmpdir(), "soda-test-home-"));

const env = { ...process.env };
if (sandboxHome) {
  env.HOME = sandboxHome;
  env.USERPROFILE = sandboxHome;
  env.LOCALAPPDATA = join(sandboxHome, "AppData", "Local");
}

const fileConcurrency = opts.concurrency ?? defaultConcurrency(opts.patterns);
const slowThresholdMs = opts.slowThresholdMs ?? budgets.slowThresholdMs;

let exitCode = 0;
let totalTests = 0;
let totalPass = 0;
let totalFail = 0;
let totalSkip = 0;
const failedFiles = [];
const results = [];
const budgetViolations = [];
const startedAt = Date.now();
const startedAtIso = new Date(startedAt).toISOString();

try {
  const queue = [...allFiles];
  let running = 0;
  let stopScheduling = false;

  await new Promise((resolveAll) => {
    const tryStart = () => {
      while (!stopScheduling && running < fileConcurrency && queue.length > 0) {
        const file = queue.shift();
        running++;
        runFile(file, opts, env).then((r) => {
          results.push(r);
          process.stdout.write(r.stdout);
          totalTests += r.tests;
          totalPass += r.pass;
          totalFail += r.fail;
          totalSkip += r.skipped;
          if (r.code !== 0 && r.fail === 0) {
            totalFail += 1;
          }
          if (r.code !== 0) {
            failedFiles.push(r.file);
            if (opts.failFast) {
              stopScheduling = true;
            }
          }
          for (const t of r.testTimings) {
            const maxMs = budgetFor(t, budgets);
            if (t.status !== "skip" && Number.isFinite(maxMs) && t.durationMs > maxMs) {
              budgetViolations.push({ ...t, maxMs });
            }
          }
          running--;
          if ((queue.length === 0 || stopScheduling) && running === 0) {
            resolveAll();
          } else {
            tryStart();
          }
        });
      }
    };
    tryStart();
  });

  if (budgetViolations.length) {
    exitCode = 1;
  }
  if (failedFiles.length) {
    exitCode = 1;
  }

  const elapsedMs = Date.now() - startedAt;
  const slowFiles = [...results].sort((a, b) => b.durationMs - a.durationMs).slice(0, 10);
  const allTests = results.flatMap((r) => r.testTimings);
  const slowTests = [...allTests].sort((a, b) => b.durationMs - a.durationMs).slice(0, 10);
  const thresholdTests = allTests
    .filter((t) => t.status !== "skip" && t.durationMs >= slowThresholdMs)
    .sort((a, b) => b.durationMs - a.durationMs);
  const skippedTests = allTests.filter((t) => t.status === "skip").slice(0, 20);

  console.log("");
  console.log("# Test Summary");
  console.log(`#   files ${results.length}/${allFiles.length} | tests ${totalTests} | pass ${totalPass} | fail ${totalFail} | skip ${totalSkip}`);
  console.log(`#   wall ${(elapsedMs / 1000).toFixed(1)}s | pal ${palFilter.pal} | concurrency ${fileConcurrency} | report ${opts.reportPath}`);
  if (opts.namePattern) {
    console.log(`#   name pattern ${opts.namePattern}`);
  }

  printSection("Failures", failedFiles.map((f) => `#   ${f}`));
  printSection(
    "Budget violations",
    budgetViolations.map((t) => `#   ${(t.durationMs / 1000).toFixed(1)}s > ${(t.maxMs / 1000).toFixed(1)}s  ${t.file}  ${t.name}`),
  );
  printSection(
    "Slowest files",
    slowFiles.map((r) => `#   ${(r.durationMs / 1000).toFixed(1)}s  ${r.file}  (${r.tests} tests)`),
  );
  printSection(
    "Slowest tests",
    slowTests.map((t) => `#   ${(t.durationMs / 1000).toFixed(1)}s  ${t.file}  ${t.name}`),
  );
  printSection(
    `Tests over slow threshold (${(slowThresholdMs / 1000).toFixed(1)}s)`,
    thresholdTests.map((t) => `#   ${(t.durationMs / 1000).toFixed(1)}s  ${t.file}  ${t.name}`),
  );
  printSection("Skipped tests", skippedTests.map((t) => `#   ${t.file}  ${t.name}`));

  writeReport(opts.reportPath, {
    budgetsPath: opts.budgetsPath,
    budgetViolations,
    concurrency: fileConcurrency,
    elapsedMs,
    failFast: opts.failFast,
    files: results.map(({ stdout: _stdout, ...r }) => r),
    namePattern: opts.namePattern,
    patterns: opts.patterns,
    slowThresholdMs,
    slowFiles: slowFiles.map(({ stdout: _stdout, ...r }) => r),
    slowTests,
    startedAt: startedAtIso,
    thresholdTests,
    totals: {
      filesDiscovered: allFiles.length,
      filesRun: results.length,
      fail: totalFail,
      pass: totalPass,
      skipped: totalSkip,
      tests: totalTests,
    },
  });
} finally {
  if (sandboxHome) {
    rmSync(sandboxHome, { recursive: true, force: true });
  }
}
process.exit(exitCode);
