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
import { dirname, join, relative } from "node:path";
import { pathToFileURL } from "node:url";
import { minimatch } from "minimatch";
import { spawn } from "node:child_process";

const DEFAULT_PATTERN = "test/**/*.test.ts";
const DEFAULT_REPORT = "test-results/soda-tests.json";
const DEFAULT_BUDGETS = "test/perf-budgets.json";
const PAL_MANIFEST = "test/pal-manifest.json";
const SUBPROCESS_GUARD = pathToFileURL(join(process.cwd(), "test", "no-subprocess-guard.mjs")).href;

/**
* Output grammar:
*   PASS tests=<n> files=<n> pass=<n> fail=<n> skip=<n> durationMs=<ms>
*   FAIL <file>   failed=<n>   total=<n>   durationMs=<ms>
*   ::error file=<file>,line=<line>,col=<col>,title=<title>::<message>
*
* Passing runs emit a single stable PASS summary. Failing files emit a FAIL header,
* replay the captured TAP detail, and then any extracted GitHub annotations.
* Slowest files, slowest tests, threshold tests, and skipped tests are only
* shown when --verbose is passed.
*/

const style = {
  green: (value) => `\x1b[32m${value}\x1b[0m`,
  red: (value) => `\x1b[31m${value}\x1b[0m`,
  yellow: (value) => `\x1b[33m${value}\x1b[0m`,
  dim: (value) => `\x1b[2m${value}\x1b[0m`,
};

/**
* PAL routing is mode-driven:
*
*   --mode prod    : every discovered file on production.
*   --mode ci      : files listed in test/pal-manifest.json interop run on
*                    production; every other file runs on memory.
*   --mode default : files listed in test/pal-manifest.json interop are skipped;
*                    every remaining file runs on memory.
*
*   --pal <name>   : force every selected file to that PAL and overrides --mode.
*   no --mode/--pal: use SODA_TEST_PAL when set, otherwise production.
*/
function resolveRouting() {
  let interopFiles = new Set();
  try {
    const manifest = JSON.parse(readFileSync(PAL_MANIFEST, "utf8"));
    interopFiles = new Set(manifest.interop ?? []);
  } catch (err) {
    if (!(err && err.code === "ENOENT")) {
      throw err;
    }
  }
  const forced = opts.pal ? (opts.pal === "memory" ? "memory" : "production") : null;
  const envPal = process.env.SODA_TEST_PAL === "memory" ? "memory" : "production";
  const palFor = (file) => {
    if (forced) {
      return forced;
    }
    if (!opts.mode) {
      return envPal;
    }
    const normalized = file.split("\\").join("/");
    if (opts.mode === "prod") {
      return "production";
    }
    if (opts.mode === "ci") {
      return interopFiles.has(normalized) ? "production" : "memory";
    }
    return "memory";
  };
  const label = forced ? `${forced} (forced)` : opts.mode ?? envPal;
  return { label, palFor };
}

function usage() {
  console.log(`Usage: node test/run.mjs [options] [glob...]

Options:
 --fail-fast                 Stop scheduling new files after the first failing file
 --mode <name>               PAL routing: prod (all files on production), ci
                             (interop files on production, all others on memory),
                             or default (skip interop files and run the rest on memory)
 --pal <name>                Force the PAL (production | memory). Overrides the
                             SODA_TEST_PAL env var for this run and its children
 --name <pattern>            Run tests whose names match the node:test pattern
 --slow-threshold <ms>       Override the slow-test reporting threshold
 --concurrency <n>           Override file-level concurrency
 --report <path>             Write JSON report path (default: ${DEFAULT_REPORT})
 --budgets <path>            Read perf budget JSON path (default: ${DEFAULT_BUDGETS})
 --verbose                   Show slowest files, slowest tests, threshold tests,
                             and skipped tests sections
 --help                      Show this help
`);
}

function parseArgs(argv) {
  const opts = {
    budgetsPath: DEFAULT_BUDGETS,
    concurrency: null,
    failFast: false,
    mode: null,
    namePattern: null,
    pal: null,
    patterns: [],
    reportPath: DEFAULT_REPORT,
    slowThresholdMs: null,
    verbose: false,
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
    } else if (key === "--mode") {
      opts.mode = valueAfterEquals ?? argv[++i];
    } else if (key === "--pal") {
      opts.pal = valueAfterEquals ?? argv[++i];
    } else if (key === "--verbose") {
      opts.verbose = true;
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

function normalizeOutputPath(file) {
  if (!file) {
    return "";
  }
  const normalized = file.split("\\").join("/");
  try {
    const relativePath = relative(process.cwd(), normalized);
    if (relativePath && !relativePath.startsWith("..") && !relativePath.startsWith("/")) {
      return relativePath.split("\\").join("/");
    }
  } catch {
    // Fall through to the original path.
  }
  return normalized;
}

function extractTapFailureMetadata(stdout) {
  const titleMatch = stdout.match(/^\s*not ok\s+\d+\s+-\s+(.+)$/m);
  const title = titleMatch ? titleMatch[1].trim() : "";
  const locationMatch = stdout.match(/^\s*location:\s*'([^']+)'/m);
  const location = locationMatch ? locationMatch[1] : "";
  const locationParts = location.match(/^(.*):(\d+):(\d+)$/);

  let message = "";
  const multilineMatch = stdout.match(/^\s*(error|message):\s*\|-(?:\r?\n)((?:^\s{4}.*(?:\r?\n|$))*)/m);
  if (multilineMatch) {
    message = multilineMatch[2]
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter(Boolean)
      .join(" ");
  }
  if (!message) {
    const inlineMatch = stdout.match(/^\s*(error|message):\s*'([^']+)'/m);
    if (inlineMatch) {
      message = inlineMatch[2].trim();
    }
  }
  if (!message) {
    const stackMatch = stdout.match(/^\s*stack:\s*\|-(?:\r?\n)((?:^\s{4}.*(?:\r?\n|$))*)/m);
    if (stackMatch) {
      message = stackMatch[2]
        .split(/\r?\n/)
        .map((line) => line.trim())
        .filter(Boolean)
        .join(" ");
    }
  }

  return {
    title,
    message: message || "test failed",
    location: locationParts ? { file: locationParts[1], line: locationParts[2], column: locationParts[3] } : null,
  };
}

function extractGitHubAnnotations(stdout, file) {
  const metadata = extractTapFailureMetadata(stdout);
  if (!metadata.title && !metadata.message) {
    return [];
  }
  const location = metadata.location;
  if (!location) {
    return [];
  }
  const pathPart = normalizeOutputPath(location.file);
  const line = location.line;
  const column = location.column;
  const title = metadata.title || "test";
  const message = metadata.message || "test failed";
  const annotationTarget = pathPart || normalizeOutputPath(file);
  return [`::error file=${annotationTarget},line=${line},col=${column},title=${title}::${message}`];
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
    const args = ["--import", "tsx", "--import", SUBPROCESS_GUARD, "--test-reporter=tap", nodeTestConcurrencyFlag(file)];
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
  console.log(style.dim(`# ${title}`));
  for (const row of rows) {
    console.log(row);
  }
}

function summaryLine(label, elapsedMs) {
  const fields = `tests=${totalTests} files=${results.length} pass=${totalPass} fail=${totalFail} skip=${totalSkip} durationMs=${Math.max(0, Math.round(elapsedMs))}`;
  return label === "PASS" ? `${style.green("PASS")} ${fields}` : `${style.red("FAIL")} ${fields}`;
}

const opts = parseArgs(process.argv.slice(2));
const budgets = loadBudgets(opts.budgetsPath);
const routing = resolveRouting();
const discoveredFiles = discoverFiles(opts.patterns);
let allFiles = discoveredFiles;
if (opts.mode === "default") {
  const manifest = JSON.parse(readFileSync(PAL_MANIFEST, "utf8"));
  const interop = new Set(manifest.interop ?? []);
  allFiles = discoveredFiles.filter((file) => !interop.has(file.split("\\").join("/")));
}

if (allFiles.length === 0) {
  console.error(`No test files found matching: ${opts.patterns.join(", ")}`);
  process.exit(1);
}

const sandboxHome = process.env.SODA_TEST_REAL_HOME
  ? null
  : mkdtempSync(join(tmpdir(), "soda-test-home-"));

const env = { ...process.env };
// The PAL is chosen per file by the router, so the inherited value must not
// leak into children as a default.
delete env.SODA_TEST_PAL;
if (sandboxHome) {
  env.HOME = sandboxHome;
  env.USERPROFILE = sandboxHome;
  env.LOCALAPPDATA = join(sandboxHome, "AppData", "Local");
}

const palCounts = { memory: 0, production: 0 };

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
        const pal = routing.palFor(file);
        palCounts[pal] += 1;
        runFile(file, opts, { ...env, SODA_TEST_PAL: pal }).then((r) => {
          results.push(r);
          const relPath = normalizeOutputPath(r.file);
          if (r.code !== 0) {
            console.log(`${style.red("FAIL")} ${relPath}   failed=${r.fail}   total=${r.tests}   durationMs=${Math.max(0, Math.round(r.durationMs))}`);
            process.stdout.write(r.stdout);
            for (const annotation of extractGitHubAnnotations(r.stdout, relPath)) {
              console.log(annotation);
            }
          }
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

  if (failedFiles.length) {
    console.log("");
  }
  console.log(summaryLine(exitCode === 0 ? "PASS" : "FAIL", elapsedMs));
  console.log(style.dim(`# files ${results.length}/${allFiles.length} | mode ${routing.label} | pal mem ${palCounts.memory}/prod ${palCounts.production} | concurrency ${fileConcurrency}`));
  if (opts.namePattern) {
    console.log(style.dim(`# name pattern ${opts.namePattern}`));
  }

  printSection("Failures", failedFiles.map((f) => style.red(`#   ${f}`)));
  printSection(
    "Budget violations",
    budgetViolations.map((t) => style.yellow(`#   ${(t.durationMs / 1000).toFixed(1)}s > ${(t.maxMs / 1000).toFixed(1)}s  ${t.file}  ${t.name}`)),
  );
  if (opts.verbose) {
    printSection(
      "Slowest files",
      slowFiles.map((r) => style.yellow(`#   ${(r.durationMs / 1000).toFixed(1)}s  ${r.file}  (${r.tests} tests)`)),
    );
    printSection(
      "Slowest tests",
      slowTests.map((t) => style.yellow(`#   ${(t.durationMs / 1000).toFixed(1)}s  ${t.file}  ${t.name}`)),
    );
    printSection(
      `Tests over slow threshold (${(slowThresholdMs / 1000).toFixed(1)}s)`,
      thresholdTests.map((t) => style.yellow(`#   ${(t.durationMs / 1000).toFixed(1)}s  ${t.file}  ${t.name}`)),
    );
    printSection("Skipped tests", skippedTests.map((t) => style.dim(`#   ${t.file}  ${t.name}`)));
  }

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
