// Cross-platform test runner — expands globs and runs each file under node:test.
// Sandboxes HOME/USERPROFILE to a tmpdir so tests cannot read the developer's
// real ~/.soda/ state, mirroring CI exactly. Set SODA_TEST_REAL_HOME=1 to opt out.
//
// Avoids `node --test` worker subprocesses. Uses one process per file, plus
// bounded file-level parallelism. Reports slow files, slow tests, budget
// violations, and writes a JSON report artifact for trend tracking.
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir, cpus } from "node:os";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { minimatch } from "minimatch";
import { Worker } from "node:worker_threads";

const DEFAULT_PATTERN = "test/**/*.test.ts";
const DEFAULT_REPORT = "test-results/soda-tests.json";
const DEFAULT_BUDGETS = "test/perf-budgets.json";
const runnerDirectory = dirname(fileURLToPath(import.meta.url));

// Bare "tsx" can fail to resolve inside eval workers; pin an absolute loader URL.
// tsx does not export dist/loader.mjs through package exports, so resolve by path.
// Walk up from this file so both source and compiled copies of run.mjs work.
function resolveTsxLoaderUrl() {
  let cursor = runnerDirectory;
  for (;;) {
    const candidate = join(cursor, "node_modules", "tsx", "dist", "loader.mjs");
    if (existsSync(candidate)) {
      return pathToFileURL(candidate).href;
    }
    const parent = dirname(cursor);
    if (parent === cursor) {
      break;
    }
    cursor = parent;
  }
  return pathToFileURL(join(process.cwd(), "node_modules", "tsx", "dist", "loader.mjs")).href;
}
// Detached server contracts own processes beyond the test-file process. Keep
// them exclusive from other production-PAL processes while MemoryPal work runs.
const EXCLUSIVE_FILES = new Set([
  "test/contracts/vdiff/vdiff-nonblocking-subprocess.test.ts",
]);

const DESCENDANT_GIT_TRACE_ENV = "SODA_TEST_DESCENDANT_GIT_TRACE";

function readDescendantGitTrace(tracePath) {
  if (!existsSync(tracePath)) {
    return [];
  }
  const contents = readFileSync(tracePath, "utf8");
  if (contents.trim() === "") {
    return [];
  }
  return contents.split(/\r?\n/).filter(Boolean).map((line, index) => {
    let record;
    try {
      record = JSON.parse(line);
    } catch (error) {
      throw new Error(`invalid descendant git trace record ${index + 1}: ${error.message}`);
    }
    if (
      !record ||
      !Array.isArray(record.argv) ||
      !record.argv.every((arg) => typeof arg === "string") ||
      typeof record.cwd !== "string" ||
      !Number.isInteger(record.status) ||
      !Number.isInteger(record.stdoutBytes) ||
      record.stdoutBytes < 0 ||
      !Number.isInteger(record.stderrBytes) ||
      record.stderrBytes < 0 ||
      !Number.isFinite(record.elapsedMs) ||
      record.elapsedMs < 0
    ) {
      throw new Error(`invalid descendant git trace record ${index + 1}`);
    }
    return record;
  });
}


export function exclusiveFilePaths() {
  return [...EXCLUSIVE_FILES];
}

class RunnerExit extends Error {
  constructor(code) {
    super(`runner exit ${code}`);
    this.code = code;
  }
}

/**
* Output grammar:
*   PASS tests=<n> files=<n> pass=<n> fail=<n> durationMs=<ms>
*   FAIL <file>   failed=<n>   total=<n>   durationMs=<ms>
*   ::error file=<file>,line=<line>,col=<col>,title=<title>::<message>
*
* Passing runs emit a single stable PASS summary. Failing files emit a FAIL header,
* replay the captured TAP detail, and then any extracted GitHub annotations.
* Slowest files, slowest tests, and threshold tests are only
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
*   --mode default : files listed in test/pal-manifest.json interop are excluded;
*                    every remaining file runs on memory.
*
*   --pal <name>   : force every selected file to that PAL and overrides --mode.
*   no --mode/--pal: use SODA_TEST_PAL when set, otherwise memory.
*/
function readPalManifest() {
  const manifestPath = join(process.cwd(), "test", "pal-manifest.json");
  const parsed = JSON.parse(readFileSync(manifestPath, "utf8"));
  return {
    interop: Array.isArray(parsed.interop) ? parsed.interop : [],
    platformExcludes: parsed.platformExcludes && typeof parsed.platformExcludes === "object" ? parsed.platformExcludes : {},
  };
}

function manifestPathFor(file, opts) {
  const normalized = file.split("\\").join("/");
  return opts.precompiled && normalized.endsWith(".js") ? `${normalized.slice(0, -3)}.ts` : normalized;
}

function isExclusiveFile(file, opts) {
  return EXCLUSIVE_FILES.has(manifestPathFor(file, opts));
}

export function resolveRouting(opts = {}, env = process.env) {
  const manifest = readPalManifest();
  const interopFiles = new Set(manifest.interop);
  const forced = opts.pal ? (opts.pal === "memory" ? "memory" : "production") : null;
  const envPal = env.SODA_TEST_PAL === "production" ? "production" : "memory";
  const palFor = (file) => {
    const normalized = file.split("\\").join("/");
    const manifestPath = manifestPathFor(file, opts);
    if (forced) {
      return forced;
    }
    if (opts.mode === "prod") {
      return "production";
    }
    if (normalized.startsWith("test/contracts/")) {
      return "production";
    }
    if (opts.mode === "ci" && interopFiles.has(manifestPath)) {
      return "production";
    }
    if (!opts.mode) {
      return envPal;
    }
    return "memory";
  };
  return { palFor };
}

export function filterRunnableFiles(files, opts, platform = process.platform) {
  const manifest = readPalManifest();
  const interopFiles = new Set(manifest.interop);
  const platformExcludes = new Set(manifest.platformExcludes[platform] ?? []);
  return files.filter((file) => {
    const manifestPath = manifestPathFor(file, opts);
    if (platformExcludes.has(manifestPath)) {
      return false;
    }
    if (opts.mode === "default" && interopFiles.has(manifestPath)) {
      return false;
    }
    return true;
  });
}

function usage(log = console.log) {
  log(`Usage: node test/run.mjs [options] [glob...]
  
Options:
--fail-fast                 Stop scheduling new files after the first failing file
--mode <default|ci|prod>    Choose PAL routing mode
--pal <memory|production>   Force every selected file to one PAL
--name <pattern>            Run tests whose names match the node:test pattern
--slow-threshold <ms>       Override the slow-test reporting threshold
--concurrency <n>           Override file-level concurrency
--report <path>             Write JSON report path (default: ${DEFAULT_REPORT})
--budgets <path>            Read perf budget JSON path (default: ${DEFAULT_BUDGETS})
--precompiled               Run already-emitted JavaScript tests without tsx
--verbose                   Show slowest files, slowest tests, and threshold tests
--help                      Show this help
`);
}

function parseArgs(argv, { log = console.log, error = console.error, exit = (code) => {
  throw new RunnerExit(code);
} } = {}) {
  const opts = {
    budgetsPath: DEFAULT_BUDGETS,
    concurrency: null,
    failFast: false,
    mode: null,
    namePattern: null,
    pal: null,
    patterns: [],
    precompiled: false,
    reportPath: DEFAULT_REPORT,
    slowThresholdMs: null,
    verbose: false,
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const valueAfterEquals = arg.includes("=") ? arg.slice(arg.indexOf("=") + 1) : null;
    const key = arg.includes("=") ? arg.slice(0, arg.indexOf("=")) : arg;

    if (key === "--help" || key === "-h") {
      usage(log);
      exit(0);
    } else if (key === "--fail-fast") {
      opts.failFast = true;
    } else if (key === "--mode") {
      opts.mode = valueAfterEquals ?? argv[++i];
      if (!["default", "ci", "prod"].includes(opts.mode)) {
        error(`Invalid --mode: ${opts.mode}`);
        usage(log);
        exit(2);
      }
    } else if (key === "--pal") {
      opts.pal = valueAfterEquals ?? argv[++i];
      if (!["memory", "production"].includes(opts.pal)) {
        error(`Invalid --pal: ${opts.pal}`);
        usage(log);
        exit(2);
      }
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
    } else if (key === "--precompiled") {
      opts.precompiled = true;
    } else if (arg.startsWith("--")) {
      error(`Unknown option: ${arg}`);
      usage(log);
      exit(2);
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

function precompiledPatterns(patterns) {
  return patterns.map((pattern) => pattern.endsWith(".ts") ? `${pattern.slice(0, -3)}.js` : pattern.replace(/\.ts\b/g, ".js"));
}

function enterPrecompiledRoot() {
  const compiledRoot = join(process.cwd(), "test-results", "compiled");
  try {
    if (process.cwd() !== compiledRoot && readdirSync(compiledRoot, { withFileTypes: true }).some((entry) => entry.name === "test")) {
      process.chdir(compiledRoot);
    }
  } catch (err) {
    if (!(err && err.code === "ENOENT")) {
      throw err;
    }
  }
}

// Compiled-root runs must load emitted support modules, but nested fixture paths may still stay .ts so source fixtures resolve from the original tree.
// Do not mix an emitted installer with source fixtures: that splits module
// identity and leaves the git backend unset in the fixture graph.
function resolveBackendInstallerUrl(cwd) {
  const supportRoot = join(cwd, "test", "support");
  const compiledInstallerPath = join(supportRoot, "testBackend.js");
  const sourceInstallerPath = join(supportRoot, "testBackend.ts");
  const normalizedCwd = cwd.split(/[\\/]/).join("/");
  const isCompiledRoot = normalizedCwd.endsWith("/test-results/compiled");
  if (isCompiledRoot || existsSync(compiledInstallerPath)) {
    return pathToFileURL(compiledInstallerPath).href;
  }
  return pathToFileURL(sourceInstallerPath).href;
}

function loadBudgets(path) {
  const empty = { defaultTestMs: 120_000, slowThresholdMs: 10_000, tests: [], contracts: {} };
  try {
    const parsed = JSON.parse(readFileSync(path, "utf8"));
    return {
      defaultTestMs: Number(parsed.defaultTestMs ?? 120_000),
      slowThresholdMs: Number(parsed.slowThresholdMs ?? 10_000),
      tests: Array.isArray(parsed.tests) ? parsed.tests : [],
      contracts: parsed.contracts && typeof parsed.contracts === "object" ? parsed.contracts : {},
    };
  } catch (err) {
    if (err && err.code === "ENOENT") {
      return empty;
    }
    throw err;
  }
}

// The ledger records the EXACT spawn count last measured for every contract
// file. perFileSpawnBudget is only a ceiling, so a file sitting at 12 spawns can
// grow to 40 without tripping anything; comparing against the recorded exact
// value closes that gap and names the file that grew.
//
// The path MUST be resolved against the caller's cwd. prepare-tests copies
// ledger.json into test-results/compiled, and a precompiled run has already
// chdir'd there, so a relative read would compare against a stale mirror and
// silently disagree with the working tree the refresh script writes.
function loadContractLedger(path) {
  try {
    const parsed = JSON.parse(readFileSync(path, "utf8"));
    const spawnsByFile = new Map();
    for (const [file, entry] of Object.entries(parsed.files ?? {})) {
      const spawns = Number(entry?.spawns);
      if (Number.isInteger(spawns) && spawns >= 0) {
        spawnsByFile.set(file, spawns);
      }
    }
    return spawnsByFile;
  } catch {
    // Returning empty disables the gate, so say so rather than going quiet:
    // an inert gate that reports nothing is worse than no gate at all.
    return null;
  }
}

// A report may come from a source run or a precompiled run, so the key drops
// the extension and stays comparable across both.
function priorCostKey(file) {
  if (typeof file !== "string" || file.length === 0) {
    return "";
  }
  return file.split("\\").join("/").replace(/\.(?:ts|js|mjs|cjs)$/, "");
}

// Priors come from the previous run's report. A missing or unreadable report is
// normal on a first run and must leave scheduling untouched rather than fail.
function loadPriorDurations(path) {
  try {
    const parsed = JSON.parse(readFileSync(path, "utf8"));
    const priors = new Map();
    for (const entry of Array.isArray(parsed.files) ? parsed.files : []) {
      const key = priorCostKey(entry?.file);
      const durationMs = Number(entry?.durationMs);
      if (key !== "" && Number.isFinite(durationMs) && durationMs >= 0) {
        priors.set(key, Math.max(priors.get(key) ?? 0, durationMs));
      }
    }
    return priors;
  } catch {
    return new Map();
  }
}

// Longest-processing-time-first. Draining a queue in alphabetical order lets an
// expensive file start late, so its tail alone extends the makespan past the
// point where every other file is done. A file with no prior is costed at the
// median of the files that do have one, so a newly added file neither displaces
// a known long file nor gets stranded at the tail. Ties keep the caller's order.
function orderByPriorCost(files, priors) {
  const known = files
    .map((file) => priors.get(priorCostKey(file)))
    .filter((durationMs) => durationMs !== undefined)
    .sort((a, b) => a - b);
  if (known.length === 0) {
    return [...files];
  }
  const unknownCost = known[Math.floor(known.length / 2)];
  const costOf = (file) => priors.get(priorCostKey(file)) ?? unknownCost;
  return [...files].sort((a, b) => costOf(b) - costOf(a) || a.localeCompare(b));
}

function defaultConcurrency(_patterns, env = process.env) {
  // The cap is min(cpus, 8) so low-core machines keep their core count and
  // four-core CI still runs at four. Eight balances total wall time against
  // contention. The git-heavy contract files do inflate under contention as
  // more workers spawn git subprocesses. Measured on a 22-core machine the
  // whole suite still drops from about 52s at four workers to about 41s at
  // eight, while sixteen nearly doubles the slowest contract files for a
  // fragile gain. Set SODA_TEST_CONCURRENCY to override locally.
  const cpuLimit = Math.min(cpus().length, 8);
  const raw = env.SODA_TEST_CONCURRENCY ?? String(cpuLimit);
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
    const result = line.match(/^\s*(ok|not ok)\s+\d+\s+-\s+(.+?)(?:\s+#\s+TODO\b.*)?$/);
    if (result) {
      current = {
        file,
        name: result[2].trim(),
        durationMs: Number.NaN,
        status: result[1] === "not ok" ? "fail" : "pass",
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

function runFileInProcess(file, opts, env) {
  return new Promise((resolve, reject) => {
    let settled = false;
    const startedAt = Date.now();
    const traceDirectory = mkdtempSync(join(tmpdir(), "soda-descendant-git-"));
    const tracePath = join(traceDirectory, "trace.jsonl");
    const workerEnv = {
      ...process.env,
      ...env,
      [DESCENDANT_GIT_TRACE_ENV]: tracePath,
    };
    // NODE_OPTIONS --import is not reliable for eval workers on Node 22 Windows.
    // Pass the loader on execArgv so source fixtures always get tsx transforms.
    const workerExecArgv = opts.precompiled
      ? [...process.execArgv]
      : [...process.execArgv.filter((arg) => arg !== "--import" && !/tsx[/\\]dist[/\\]loader\.mjs$/i.test(arg)), "--import", resolveTsxLoaderUrl()];
    const worker = new Worker(
      String.raw`
import { parentPort, workerData } from "node:worker_threads";
import { run as nodeTestRun } from "node:test";
 
function escapeTapString(value) {
 return String(value).replace(/'/g, "''");
}
 
const stdoutLines = ["TAP version 13"];
const rawStdoutChunks = [];
const rawStderrChunks = [];
process.stdout.write = ((chunk, enc, cb) => {
 const text = typeof chunk === "string" ? chunk : Buffer.from(chunk).toString("utf8");
 rawStdoutChunks.push(text);
 const done = typeof enc === "function" ? enc : cb;
 if (typeof done === "function") {
  done();
 }
 return true;
});
process.stderr.write = ((chunk, enc, cb) => {
 const text = typeof chunk === "string" ? chunk : Buffer.from(chunk).toString("utf8");
 rawStderrChunks.push(text);
 const done = typeof enc === "function" ? enc : cb;
 if (typeof done === "function") {
  done();
 }
 return true;
});
if (!process.execArgv.includes("--test-concurrency=false")) {
 process.execArgv.push("--test-concurrency=false");
}
globalThis.__SODA_TEST_WORKER = true;
delete process.env.NODE_TEST_CONTEXT;
delete process.env.NODE_TEST_WORKER_ID;
if (workerData.env && Object.prototype.hasOwnProperty.call(workerData.env, "SODA_TEST_PAL")) {
 process.env.SODA_TEST_PAL = workerData.env.SODA_TEST_PAL;
}

const backendModule = await import(workerData.backendInstallerUrl);
backendModule.installRunnerGitBackend(workerData.pal);
 
let summary = { counts: {} };
const skippedTests = [];
const reporter = nodeTestRun({
 cwd: workerData.cwd,
 files: [workerData.file],
 isolation: "none",
 concurrency: false,
 testNamePatterns: workerData.namePattern ? [workerData.namePattern] : undefined,
});

reporter.on("data", (event) => {
 if (event.type === "test:pass") {
   const { details, name, skip, testNumber } = event.data;
   if (skip !== undefined) {
     skippedTests.push({ name, reason: skip, testNumber });
     stdoutLines.push('not ok ' + testNumber + ' - ' + name);
     stdoutLines.push("  ---");
     stdoutLines.push('  duration_ms: ' + (details?.duration_ms ?? 0));
     stdoutLines.push("  message: 'skip id: " + escapeTapString(skip || "missing skip id") + "'");
     stdoutLines.push("  type: '" + (details?.type ?? "test") + "'");
     return;
   }
   stdoutLines.push('ok ' + testNumber + ' - ' + name);
   stdoutLines.push("  ---");
   stdoutLines.push('  duration_ms: ' + (details?.duration_ms ?? 0));
   stdoutLines.push("  type: '" + (details?.type ?? "test") + "'");
 } else if (event.type === "test:fail") {
   const { details, file: locationFile, line, name, testNumber, column } = event.data;
   const error = details?.error;
   stdoutLines.push('not ok ' + testNumber + ' - ' + name);
   stdoutLines.push("  ---");
   stdoutLines.push('  duration_ms: ' + (details?.duration_ms ?? 0));
   stdoutLines.push("  location: '" + locationFile + ':' + line + ':' + column + "'");
   if (error) {
     const message = error.message || error.cause || error.failureType || String(error);
     stdoutLines.push("  message: '" + escapeTapString(message) + "'");
     if (error.stack) {
       const stackLines = error.stack.split(/\r?\n/).map((stackLine) => stackLine.trim()).filter(Boolean);
       if (stackLines.length > 0) {
         stdoutLines.push("  stack: |-");
         for (const stackLine of stackLines) {
           stdoutLines.push('    ' + stackLine);
         }
       }
     }
   } else {
     stdoutLines.push("  message: 'test failed'");
   }
   stdoutLines.push("  type: '" + (details?.type ?? "test") + "'");
 } else if (event.type === "test:todo") {
   const { details, name, testNumber } = event.data;
   stdoutLines.push('ok ' + testNumber + ' - ' + name + ' # TODO');
   stdoutLines.push("  ---");
   stdoutLines.push("  type: '" + (details?.type ?? "test") + "'");
 } else if (event.type === "test:skip") {
   const { details, name, skip, testNumber } = event.data;
   skippedTests.push({ name, reason: skip, testNumber });
   stdoutLines.push('not ok ' + testNumber + ' - ' + name);
   stdoutLines.push("  ---");
   stdoutLines.push('  duration_ms: ' + (details?.duration_ms ?? 0));
   stdoutLines.push("  message: 'skip id: " + escapeTapString(skip || "missing skip id") + "'");
   stdoutLines.push("  type: '" + (details?.type ?? "test") + "'");
 } else if (event.type === "test:summary") {
   summary = event.data;
 }
});

reporter.on("error", (err) => {
 parentPort.postMessage({ type: "error", error: err && err.stack ? err.stack : String(err) });
});

reporter.on("end", () => {
 const counts = summary.counts ?? {};
 const cancelled = Number(counts.cancelled ?? 0);
 const unsupportedSkips = Math.max(Number(counts.skipped ?? 0), skippedTests.length);
 const failed = Number(counts.failed ?? 0) + cancelled + unsupportedSkips;
 const code = failed || summary.success === false ? 1 : 0;
 for (let i = skippedTests.length; i < unsupportedSkips; i++) {
   stdoutLines.push("not ok 1 - skipped tests are not supported");
   stdoutLines.push("  ---");
   stdoutLines.push("  message: 'skip id: missing skip id'");
   stdoutLines.push("  type: 'test'");
 }
 stdoutLines.push('# tests ' + (counts.tests ?? 0));
 stdoutLines.push('# pass ' + (counts.passed ?? 0));
 stdoutLines.push('# fail ' + failed);
 stdoutLines.push('# todo ' + (counts.todo ?? 0));
 stdoutLines.push('# duration_ms ' + Math.max(0, Math.round(summary.duration_ms ?? 0)));
 parentPort.postMessage({
   type: "result",
   result: {
     stdout: stdoutLines.join("\n"),
     rawStdout: rawStdoutChunks.join(""),
     rawStderr: rawStderrChunks.join(""),
     code,
     tests: Number(counts.tests ?? 0),
     pass: Number(counts.passed ?? 0),
     fail: failed,
     gitSpawns: backendModule.runnerGitSpawnCount ? backendModule.runnerGitSpawnCount() : 0,
     gitMs: backendModule.runnerGitMs ? backendModule.runnerGitMs() : 0,
     gitVerbs: backendModule.runnerGitVerbs ? backendModule.runnerGitVerbs().slice(0, 8) : [],
     gitCalls: backendModule.contractCoverageRecords ? backendModule.contractCoverageRecords() : [],
   },
 });
});
`,
      {
        eval: true,
        type: "module",
        env: workerEnv,
        execArgv: workerExecArgv,
        workerData: {
          cwd: process.cwd(),
          file,
          namePattern: opts.namePattern,
          backendInstallerUrl: resolveBackendInstallerUrl(process.cwd()),
          env,
          pal: env.SODA_TEST_PAL,
        },
      },
    );

    const finish = (callback) => {
      if (settled) {
        return;
      }
      settled = true;
      callback();
    };

    const cleanupTrace = () => {
      rmSync(traceDirectory, { recursive: true, force: true });
    };

    worker.on("message", (message) => {
      if (message.type === "result") {
        finish(() => {
          try {
            const descendantGitCalls = readDescendantGitTrace(tracePath);
            const rawOutput = [message.result.rawStdout, message.result.rawStderr].filter(Boolean).join("");
            const stdout = message.result.code === 0 || !rawOutput ? message.result.stdout : `${message.result.stdout}\n${rawOutput}`;
            cleanupTrace();
            resolve({
              file,
              stdout,
              code: message.result.code,
              tests: message.result.tests,
              pass: message.result.pass,
              fail: message.result.fail,
              testTimings: parseTapTestTimings(message.result.stdout, file),
              durationMs: Date.now() - startedAt,
              gitSpawns: Number(message.result.gitSpawns ?? 0),
              gitMs: Number(message.result.gitMs ?? 0),
              gitVerbs: message.result.gitVerbs ?? [],
              gitCalls: message.result.gitCalls ?? [],
              descendantGitSpawns: descendantGitCalls.length,
              descendantGitCalls,
            });
          } catch (error) {
            cleanupTrace();
            reject(error);
          }
        });
      } else if (message.type === "error") {
        finish(() => {
          cleanupTrace();
          reject(new Error(message.error));
        });
      }
    });

    worker.on("error", (err) => {
      finish(() => {
        cleanupTrace();
        reject(err);
      });
    });

    worker.on("exit", (code) => {
      if (!settled && code !== 0) {
        finish(() => {
          cleanupTrace();
          reject(new Error(`worker exited with code ${code}`));
        });
      }
    });
  });
}

function writeReport(reportPath, report) {
  mkdirSync(dirname(reportPath), { recursive: true });
  writeFileSync(reportPath, `${JSON.stringify(report, null, 2)}\n`, "utf8");
}

function printSection(title, rows, log) {
  if (rows.length === 0) {
    return;
  }
  log(style.dim(`# ${title}`));
  for (const row of rows) {
    log(row);
  }
}

/**
 * Effective contract lane ceiling: the ratchet-down baseline plus every
 * reviewed raise.
 *
 * The effective number is derived here rather than stored in
 * `test/perf-budgets.json` on purpose. If it were stored, a ceiling could be
 * edited upward on its own; deriving it means the only way the lane grows is by
 * appending a `ceilingRaises` entry that carries its own justification, so the
 * cost and the reason for it always land in the same diff.
 */
export function effectiveLaneCeiling(contractCfg = {}) {
  const baseline = Number(contractCfg.laneSpawnBaseline ?? Number.POSITIVE_INFINITY);
  const raises = Array.isArray(contractCfg.ceilingRaises) ? contractCfg.ceilingRaises : [];
  const raised = raises.reduce((sum, entry) => sum + Number(entry?.spawns ?? 0), 0);
  return {
    baseline,
    raised,
    ceiling: Number.isFinite(baseline) ? baseline + raised : baseline,
  };
}

function summaryLine(label, elapsedMs, totalTests, results, totalPass, totalFail) {
  const fields = `tests=${totalTests} files=${results.length} pass=${totalPass} fail=${totalFail} durationMs=${Math.max(0, Math.round(elapsedMs))}`;
  return label === "PASS" ? `${style.green("PASS")} ${fields}` : `${style.red("FAIL")} ${fields}`;
}

export async function runRunnerInProcess(args = process.argv.slice(2), options = {}) {
  return runRunner(args, { ...options, inProcess: true });
}

export async function runRunner(args = process.argv.slice(2), options = {}) {
  const log = options.log ?? console.log;
  const error = options.error ?? console.error;
  const writeStdout = options.writeStdout ?? ((chunk) => process.stdout.write(chunk));
  const writeStderr = options.writeStderr ?? ((chunk) => process.stderr.write(chunk));
  const exit = options.exit ?? ((code) => {
    throw new RunnerExit(code);
  });
  const envOverrides = options.envOverrides ?? {};

  try {
    const opts = parseArgs(args, { log, error, exit });
    // Resolve a relative report path against the caller's cwd before
    // enterPrecompiledRoot changes into the compiled tree, so the report lands
    // where the caller asked rather than under test-results/compiled.
    const originalCwd = process.cwd();
    if (opts.precompiled) {
      enterPrecompiledRoot();
    }
    const budgets = loadBudgets(opts.budgetsPath);
    const resolvedReportPath = isAbsolute(opts.reportPath)
      ? opts.reportPath
      : resolve(originalCwd, opts.reportPath);
    const priorDurations = loadPriorDurations(resolvedReportPath);
    const filePatterns = opts.precompiled ? precompiledPatterns(opts.patterns) : opts.patterns;
    const discover = options.discoverFiles ?? discoverFiles;
    const runFile = options.runFileInProcess ?? runFileInProcess;
    const discoveredFiles = discover(filePatterns);
    const allFiles = filterRunnableFiles([...discoveredFiles], opts);

    if (allFiles.length === 0) {
      error(`No test files found matching: ${opts.patterns.join(", ")}`);
      exit(1);
    }

    const sandboxHome = process.env.SODA_TEST_REAL_HOME
      ? null
      : mkdtempSync(join(tmpdir(), "soda-test-home-"));

    const env = { ...process.env, ...envOverrides };
    const routing = resolveRouting(opts, env);
    // The PAL is chosen per file by the router, so the inherited value must not
    // leak into children as a default.
    delete env.SODA_TEST_PAL;
    if (sandboxHome) {
      env.HOME = sandboxHome;
      env.USERPROFILE = sandboxHome;
      env.LOCALAPPDATA = join(sandboxHome, "AppData", "Local");
    }

    const palCounts = { memory: 0, production: 0 };
    const fileConcurrency = opts.concurrency ?? defaultConcurrency(opts.patterns, env);
    const slowThresholdMs = opts.slowThresholdMs ?? budgets.slowThresholdMs;

    let exitCode = 0;
    let totalTests = 0;
    let totalPass = 0;
    let totalFail = 0;
    const failedFiles = [];
    const results = [];
    const budgetViolations = [];
    const startedAt = Date.now();
    const startedAtIso = new Date(startedAt).toISOString();

    try {
      const queues = { memory: [], production: [], exclusive: [] };
      for (const file of orderByPriorCost(allFiles, priorDurations)) {
        if (isExclusiveFile(file, opts)) {
          queues.exclusive.push(file);
        } else {
          queues[routing.palFor(file)].push(file);
        }
      }
      const mixedPalRun = queues.memory.length > 0 && queues.production.length > 0;
      // Keep real Git work at four workers while memory tests are active.
      // Additional production workers slow both pools on Windows.
      const productionConcurrency = mixedPalRun
        ? Math.min(4, Math.max(1, Math.floor(fileConcurrency / 2)))
        : fileConcurrency;
      let running = 0;
      const runningByPal = { memory: 0, production: 0 };
      // While a production-exclusive file runs, no other production file may
      // start. MemoryPal work can continue because it does not spawn real Git.
      let exclusiveRunning = false;
      let stopScheduling = false;
      let startedFiles = 0;
      const pendingFiles = () => queues.memory.length + queues.production.length + queues.exclusive.length;
      const nextFile = () => {
        if (exclusiveRunning) {
          return queues.memory.length > 0
            ? { file: queues.memory.shift(), pal: "memory" }
            : null;
        }
        if (queues.exclusive.length > 0) {
          if (runningByPal.production === 0) {
            const file = queues.exclusive.shift();
            return { file, pal: routing.palFor(file), exclusive: true };
          }
          return queues.memory.length > 0
            ? { file: queues.memory.shift(), pal: "memory" }
            : null;
        }
        if (queues.production.length > 0 && runningByPal.production < productionConcurrency) {
          return { file: queues.production.shift(), pal: "production" };
        }
        if (queues.memory.length > 0) {
          return { file: queues.memory.shift(), pal: "memory" };
        }
        return null;
      };

      await new Promise((resolveAll) => {
        const tryStart = () => {
          while (!stopScheduling && running < fileConcurrency && pendingFiles() > 0) {
            const next = nextFile();
            if (!next) {
              break;
            }
            const { file, pal, exclusive = false } = next;
            startedFiles++;
            running++;
            runningByPal[pal] += 1;
            if (exclusive) {
              exclusiveRunning = true;
            }
            palCounts[pal] += 1;
            if (fileConcurrency === 1) {
              writeStderr(`\r\x1b[2K# running ${startedFiles}/${allFiles.length} ${normalizeOutputPath(file)}`);
            }
            runFile(file, opts, { ...env, SODA_TEST_PAL: pal }).then((r) => {
              results.push(r);
              const relPath = normalizeOutputPath(r.file);
              if (r.code !== 0) {
                log(`${style.red("FAIL")} ${relPath}   failed=${r.fail}   total=${r.tests}   durationMs=${Math.max(0, Math.round(r.durationMs))}`);
                writeStdout(r.stdout);
                for (const annotation of extractGitHubAnnotations(r.stdout, relPath)) {
                  log(annotation);
                }
              }
              totalTests += r.tests;
              totalPass += r.pass;
              totalFail += r.fail;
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
                if (Number.isFinite(maxMs) && t.durationMs > maxMs) {
                  budgetViolations.push({ ...t, maxMs });
                }
              }
              running--;
              runningByPal[pal] -= 1;
              if (exclusive) {
                exclusiveRunning = false;
              }
              if ((pendingFiles() === 0 || stopScheduling) && running === 0) {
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

      // Contract spawn budgets. Production-PAL contracts are budgeted in git
      // spawns rather than wall time: a spawn count is exact and does not move
      // with machine load, so it can gate in CI where a timing threshold only
      // flakes. The lane ceiling is absolute, not relative to a base revision,
      // because a relative gate lets every change add a few percent and permits
      // unbounded accumulation.
      const contractCfg = budgets.contracts ?? {};
      const contractResults = results.filter((r) => String(r.file).startsWith("test/contracts/"));
      const spawnWaivers = contractCfg.spawnWaivers ?? {};
      const perFileSpawnBudget = Number(contractCfg.perFileSpawnBudget ?? Number.POSITIVE_INFINITY);
      const spawnViolations = [];
      const ledgerSpawns = loadContractLedger(resolve(originalCwd, "test/contracts/ledger.json"));
      const ledgerGrowth = [];
      const ledgerShrunk = [];
      for (const r of contractResults) {
        const key = String(r.file).replace(/\.test\.js$/, ".test.ts");
        const allowed = Number(spawnWaivers[key] ?? perFileSpawnBudget);
        const spawns = Number(r.gitSpawns ?? 0);
        if (Number.isFinite(allowed) && spawns > allowed) {
          spawnViolations.push({ file: key, spawns, allowed });
        }
        const recorded = ledgerSpawns?.get(key);
        if (recorded !== undefined && spawns > recorded) {
          ledgerGrowth.push({ file: key, spawns, recorded });
        } else if (recorded !== undefined && spawns < recorded) {
          ledgerShrunk.push({ file: key, spawns, recorded });
        }
      }

      const { baseline: laneSpawnBaseline, raised: raisedSpawns, ceiling: laneCeiling } = effectiveLaneCeiling(contractCfg);      const laneFileCount = Number(contractCfg.laneFileCount ?? Number.POSITIVE_INFINITY);
      const laneSpawns = contractResults.reduce((sum, r) => sum + Number(r.gitSpawns ?? 0), 0);
      // Only a run that covered the whole lane can judge the lane total. Adding
      // a contract keeps the gate active, so new work cannot slip in under it.
      const laneChecked = contractResults.length >= laneFileCount;
      const laneExceeded = laneChecked && Number.isFinite(laneCeiling) && laneSpawns > laneCeiling;

      if (spawnViolations.length || laneExceeded || ledgerGrowth.length) {
        exitCode = 1;
        log(style.red("# contract spawn budget exceeded"));
        for (const v of spawnViolations) {
          log(style.red(`#   ${v.file} issued ${v.spawns} git spawns (budget ${v.allowed}).`));
        }
        for (const v of ledgerGrowth) {
          log(style.red(`#   ${v.file} issued ${v.spawns} git spawns but the ledger records ${v.recorded}.`));
        }
        if (laneExceeded) {
          log(style.red(`#   test/contracts total ${laneSpawns} git spawns exceeds the lane ceiling of ${laneCeiling}.`));
        }
        log(
          style.yellow(
            "#\n" +
            "#   WHY THIS FAILS: test/contracts runs on the production PAL, so each spawn is a real process\n" +
            "#   costing roughly 90ms. Spawn count is budgeted instead of wall time because a count is exact\n" +
            "#   and does not move with machine load, so it can gate reliably in CI.\n" +
            "#\n" +
            "#   THE TEST: if an assertion stays true when git's clean/smudge/eol/attribute filters are the\n" +
            "#   identity, it is a scenario, not a git boundary.\n" +
            "#\n" +
            "#   CORRECT FIX: move the scenario to a MemoryPal component test under test/component/, keeping\n" +
            "#   only the git-boundary assertion in the contract.\n" +
            "#\n" +
            "#   DO NOT edit laneSpawnBaseline upward. It is absolute and only ever ratchets DOWN to a\n" +
            "#   freshly measured lane total. A ceiling that follows the code is not a ceiling, and a\n" +
            "#   relative gate is exactly what let contracts grow to 55% of suite work before this existed.\n" +
            "#\n" +
            "#   IF THE NEW SPAWNS ARE GENUINELY JUSTIFIED: append a contracts.ceilingRaises entry giving\n" +
            "#   spawns, date, reason and approver. That is the only sanctioned way the lane grows, and it\n" +
            "#   is reviewable because the justification lands in the same diff as the cost.\n" +
            "#\n" +
            "#   DO NOT add or raise a contracts.spawnWaivers entry to silence a NEW violation. That map is a\n" +
            "#   snapshot of debt that predates this budget. Raise an existing entry only if the extra spawns\n" +
            "#   are genuinely the boundary being proven (a real hook process, a filter, a buffer cap), and\n" +
            "#   say which behaviour in the comment.\n" +
            "#\n" +
            "#   A LEDGER MISMATCH means a file issued more git than test/contracts/ledger.json records, even\n" +
            "#   if it stayed under its ceiling. The ledger holds exact measured counts precisely so growth\n" +
            "#   inside a ceiling cannot hide. Justify the extra spawns, then refresh with\n" +
            "#   scripts/refresh-contract-ledger.mjs so the new number lands in the same diff as the reason.",
          ),
        );
      } else if (laneChecked) {
        const ceilingDetail = raisedSpawns > 0 ? ` (baseline ${laneSpawnBaseline} + ${raisedSpawns} raised)` : "";
        log(`# contract spawns ${laneSpawns}/${laneCeiling}${ceilingDetail} across ${contractResults.length} files`);
        if (ledgerSpawns === null) {
          log(style.yellow("#   test/contracts/ledger.json is missing or unreadable, so the exact per-file spawn gate did NOT run."));
        }
        if (ledgerShrunk.length) {
          // A decrease is the goal, but leaving it unrecorded keeps the gate
          // looser than the code now warrants.
          log(style.yellow(`#   ${ledgerShrunk.length} contract file(s) now spawn fewer git processes than the ledger records; run scripts/refresh-contract-ledger.mjs to ratchet it down.`));
        }
      }
      if (failedFiles.length) {
        exitCode = 1;
      }

      const elapsedMs = Date.now() - startedAt;
      const slowFiles = [...results].sort((a, b) => b.durationMs - a.durationMs).slice(0, 10);
      const allTests = results.flatMap((r) => r.testTimings);
      const slowTests = [...allTests].sort((a, b) => b.durationMs - a.durationMs).slice(0, 10);
      const thresholdTests = allTests
        .filter((t) => t.durationMs >= slowThresholdMs)
        .sort((a, b) => b.durationMs - a.durationMs);

      if (failedFiles.length) {
        log("");
      }
      if (fileConcurrency === 1) {
        writeStderr("\r\x1b[2K");
      }
      log(summaryLine(exitCode === 0 ? "PASS" : "FAIL", elapsedMs, totalTests, results, totalPass, totalFail));
      log(style.dim(`# files ${results.length}/${allFiles.length} | pal mem ${palCounts.memory}/prod ${palCounts.production} | concurrency ${fileConcurrency}`));
      if (opts.namePattern) {
        log(style.dim(`# name pattern ${opts.namePattern}`));
      }

      printSection("Failures", failedFiles.map((f) => style.red(`#   ${f}`)), log);
      printSection(
        "Budget violations",
        budgetViolations.map((t) => style.yellow(`#   ${(t.durationMs / 1000).toFixed(1)}s > ${(t.maxMs / 1000).toFixed(1)}s  ${t.file}  ${t.name}`)),
        log,
      );
      printSection(
        "Slowest tests",
        slowTests.map((t) => style.yellow(`#   ${(t.durationMs / 1000).toFixed(1)}s  ${t.file}  ${t.name}`)),
        log,
      );
      if (opts.verbose) {
        printSection(
          "Slowest files",
          slowFiles.map((r) => style.yellow(`#   ${(r.durationMs / 1000).toFixed(1)}s  ${r.file}  (${r.tests} tests)`)),
          log,
        );
        printSection(
          "Slowest tests",
          slowTests.map((t) => style.yellow(`#   ${(t.durationMs / 1000).toFixed(1)}s  ${t.file}  ${t.name}`)),
          log,
        );
        printSection(
          `Tests over slow threshold (${(slowThresholdMs / 1000).toFixed(1)}s)`,
          thresholdTests.map((t) => style.yellow(`#   ${(t.durationMs / 1000).toFixed(1)}s  ${t.file}  ${t.name}`)),
          log,
        );
      }

      writeReport(resolvedReportPath, {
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
          tests: totalTests,
        },
      });
    } finally {
      if (sandboxHome) {
        rmSync(sandboxHome, { recursive: true, force: true });
      }
    }

    return { status: exitCode };
  } catch (err) {
    if (err instanceof RunnerExit) {
      return { status: err.code };
    }
    throw err;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  runRunner(process.argv.slice(2), {
    log: console.log,
    error: console.error,
    writeStdout: (chunk) => process.stdout.write(chunk),
  }).then((result) => {
    process.exit(result.status);
  });
}
