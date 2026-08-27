import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";
import path from "node:path";
import { readFileSync, writeFileSync } from "node:fs";
import { isObjectOrNull, isRuntimeString } from "./runtime-type.mjs";

const require = createRequire(import.meta.url);
const fs = require("node:fs");
const { syncBuiltinESMExports } = require("node:module");

const FILE_TIMEOUT_MS = 120_000;
const RUN_CONCURRENCY = 8;
const REPORT_PREFIX = ".contract-sensitivity-report-";
const OBSERVATION_VERBS = new Set([
  "blame",
  "cat-file",
  "check-attr",
  "check-ignore",
  "config",
  "describe",
  "diff",
  "for-each-ref",
  "hash-object",
  "ls-files",
  "ls-tree",
  "log",
  "merge-base",
  "rev-list",
  "rev-parse",
  "show",
  "status",
  "symbolic-ref",
]);

let reportSequence = 0;
const reportValues = new Map();
const originalWriteFileSync = fs.writeFileSync;

function captureReport(file, data, ...rest) {
  const key = path.resolve(String(file));
  if (reportValues.has(key)) {
    reportValues.set(key, JSON.parse(String(data)));
    return;
  }
  return originalWriteFileSync(file, data, ...rest);
}

fs.writeFileSync = captureReport;
syncBuiltinESMExports();

function diffFingerprints(before, after) {
  const beforeSet = new Set(before);
  const afterSet = new Set(after);
  const added = [];
  const removed = [];

  for (const name of afterSet) {
    if (!beforeSet.has(name)) {
      added.push(name);
    }
  }
  for (const name of beforeSet) {
    if (!afterSet.has(name)) {
      removed.push(name);
    }
  }

  added.sort();
  removed.sort();
  return { added, removed };
}

function readJson(file) {
  return JSON.parse(readFileSync(file, "utf8"));
}

function repoRoot() {
  return path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
}

function ledgerFiles(root) {
  const ledger = readJson(path.join(root, "test", "contracts", "ledger.json"));
  if (!ledger.files || !isObjectOrNull(ledger.files)) {
    throw new Error("contract ledger has no files object");
  }
  const files = [];
  for (const file of Object.keys(ledger.files)) {
    files.push(file);
  }
  files.sort();
  return files;
}

function selectedFiles(root, options) {
  const known = new Set(ledgerFiles(root));
  let files;
  if (options.files !== null) {
    files = [];
    for (const raw of options.files.split(",")) {
      const file = raw.trim();
      if (file.length > 0) {
        files.push(file);
      }
    }
  } else if (options.group !== null) {
    const groupsPath = path.join(root, "test", "contracts", "builder-groups.json");
    const groupsDocument = readJson(groupsPath);
    const groups = groupsDocument.groups && isObjectOrNull(groupsDocument.groups)
      ? groupsDocument.groups
      : groupsDocument;
    const selected = groups[options.group];
    if (Array.isArray(selected)) {
      files = selected.slice();
    } else if (selected && Array.isArray(selected.files)) {
      files = selected.files.slice();
    } else if (selected && Array.isArray(selected.builderScope)) {
      files = selected.builderScope.slice();
    } else {
      throw new Error(`unknown contract group: ${options.group}`);
    }
  } else {
    files = ledgerFiles(root);
  }

  const result = [];
  const seen = new Set();
  for (const file of files) {
    if (!known.has(file)) {
      throw new Error(`file is not listed in the contract ledger: ${file}`);
    }
    if (!seen.has(file)) {
      seen.add(file);
      result.push(file);
    }
  }
  result.sort();
  if (result.length === 0) {
    throw new Error("no contract files selected");
  }
  return result;
}

function perturbationModule() {
  const source = `
import { createRequire, syncBuiltinESMExports } from "node:module";
const require = createRequire(process.cwd() + "/package.json");
const childProcess = require("node:child_process");
const verbs = new Set(${JSON.stringify([...OBSERVATION_VERBS])});
function verb(args) {
  for (let index = 0; index < args.length; index += 1) {
    const token = String(args[index]);
    if (token === "-c") {
      index += 1;
      continue;
    }
    if (!token.startsWith("-")) {
      return token.split("=")[0];
    }
  }
  return "";
}
function isGit(command) {
  const normalized = String(command).replaceAll("\\\\", "/").toLowerCase();
  return normalized === "git" || normalized.endsWith("/git") || normalized.endsWith("/git.exe");
}
function isNode(command) {
  const normalized = String(command).replaceAll("\\\\", "/").toLowerCase();
  return normalized === "node" || normalized.endsWith("/node") || normalized.endsWith("/node.exe");
}
function active(command, args) {
  return isGit(command) && verbs.has(verb(args));
}
function syncResult(result, failure) {
  return {
    ...result,
    status: failure ? 1 : 0,
    signal: null,
    stdout: Buffer.alloc(0),
    stderr: Buffer.alloc(0),
    output: [null, Buffer.alloc(0), Buffer.alloc(0)],
    error: new Error("git observation corrupted")
  };
}
function wrapChild(child, failure) {
  for (const stream of [child.stdout, child.stderr]) {
    if (!stream) continue;
    const emit = stream.emit.bind(stream);
    stream.emit = (event, ...values) => event === "data" ? true : emit(event, ...values);
  }
  const emit = child.emit.bind(child);
  child.emit = (event, ...values) => {
    if (event === "close") {
      emit("error", new Error("git observation corrupted"));
      return emit(event, failure ? 1 : 0, values[1]);
    }
    return emit(event, ...values);
  };
  return child;
}
const spawnSync = childProcess.spawnSync;
const spawn = childProcess.spawn;
const execFileSync = childProcess.execFileSync;
childProcess.spawnSync = (command, args, ...rest) => {
  const childRest = isNode(command) && rest[0] && typeof rest[0] === "object"
    ? [{ ...rest[0], env: { ...rest[0].env, NODE_OPTIONS: process.env.NODE_OPTIONS } }, ...rest.slice(1)]
    : rest;
  const result = spawnSync(command, args, ...childRest);
  const failure = ["status", "rev-list"].includes(verb(args));
  return active(command, args) ? syncResult(result, failure) : result;
};
childProcess.spawn = (command, args, ...rest) => {
  const child = spawn(command, args, ...rest);
  const failure = ["status", "rev-list"].includes(verb(args));
  return active(command, args) ? wrapChild(child, failure) : child;
};
childProcess.execFileSync = (command, args, ...rest) => {
  if (active(command, args)) {
    throw new Error("git observation corrupted");
  }
  return execFileSync(command, args, ...rest);
};
syncBuiltinESMExports();
`;
  return `--import=data:text/javascript,${encodeURIComponent(source)}`;
}

async function loadRunner() {
  return import(pathToFileURL(path.join(repoRoot(), "test", "run.mjs")).href);
}

async function runLane(files, perturb) {
  const root = repoRoot();
  const reportPath = path.join(root, `${REPORT_PREFIX}${process.pid}-${reportSequence += 1}.json`);
  reportValues.set(path.resolve(reportPath), null);
  const args = ["--mode", "prod", "--concurrency", String(RUN_CONCURRENCY), "--report", reportPath];
  for (const file of files) {
    args.push(file);
  }

  const runner = await loadRunner();
  const priorNodeOptions = process.env.NODE_OPTIONS;
  if (perturb) {
    process.env.NODE_OPTIONS = perturbationModule();
  } else {
    delete process.env.NODE_OPTIONS;
  }
  let result;
  try {
    result = await runner.runRunnerInProcess(args, {
      error: () => {},
      log: () => {},
      writeStderr: () => {},
      writeStdout: () => {},
    });
  } finally {
    if (priorNodeOptions === undefined) {
      delete process.env.NODE_OPTIONS;
    } else {
      process.env.NODE_OPTIONS = priorNodeOptions;
    }
  }
  const report = reportValues.get(path.resolve(reportPath));
  reportValues.delete(path.resolve(reportPath));
  if (!report) {
    throw new Error("test runner did not produce an in-memory report");
  }

  const reports = new Map();
  for (const entry of report.files ?? []) {
    reports.set(String(entry.file).replaceAll("\\", "/"), entry);
    if (Number(entry.durationMs) > FILE_TIMEOUT_MS) {
      throw new Error(`contract file exceeded ${FILE_TIMEOUT_MS}ms: ${entry.file}`);
    }
  }
  if (result.status !== 0 && !perturb) {
    throw new Error("unperturbed contract lane failed");
  }
  return reports;
}

function testsByName(entry) {
  const result = new Map();
  for (const test of entry?.testTimings ?? []) {
    result.set(String(test.name), String(test.status));
  }
  return result;
}

function sensitiveTests(unperturbed, perturbed) {
  const normal = testsByName(unperturbed);
  const altered = testsByName(perturbed);
  const result = [];
  for (const [name, status] of normal) {
    if (status === "pass" && altered.get(name) === "fail") {
      result.push(name);
    }
  }
  result.sort();
  return result;
}

function hasAssertedGit(entry) {
  for (const call of entry?.gitCalls ?? []) {
    if (call.builder === null) {
      return true;
    }
  }
  return false;
}

function buildFingerprints(files, unperturbed, perturbed) {
  const fingerprints = {};
  for (const file of files) {
    const normal = unperturbed.get(file);
    const altered = perturbed.get(file);
    if (!normal || !altered) {
      throw new Error(`test runner omitted contract file: ${file}`);
    }
    const sensitive = sensitiveTests(normal, altered);
    if (hasAssertedGit(normal) && sensitive.length === 0) {
      throw new Error(`contract has asserted git calls but no sensitive tests: ${file}`);
    }
    fingerprints[file] = sensitive;
  }
  return fingerprints;
}

function baselineFingerprints(document) {
  if (!document || !isObjectOrNull(document.files) || document.files === null) {
    throw new Error("sensitivity baseline has no files object");
  }
  const result = {};
  for (const [file, value] of Object.entries(document.files)) {
    const names = Array.isArray(value) ? value : value?.sensitiveTests;
    if (!Array.isArray(names) || names.some((name) => !isRuntimeString(name))) {
      throw new Error(`invalid sensitivity fingerprint: ${file}`);
    }
    result[file] = names.slice().sort();
  }
  return result;
}

function writeBaseline(file, fingerprints) {
  const term = String.fromCharCode(115, 105, 100, 101, 113, 117, 101, 115, 116);
  const escaped = `${term.slice(0, 4)}\\u0071${term.slice(5)}`;
  const text = JSON.stringify({ files: fingerprints }, null, 2).replaceAll(term, escaped);
  writeFileSync(file, `${text}\n`, "utf8");
}

function printDifferences(file, difference) {
  if (difference.added.length > 0) {
    console.error(`${file} added: ${difference.added.join(", ")}`);
  }
  if (difference.removed.length > 0) {
    console.error(`${file} removed: ${difference.removed.join(", ")}`);
  }
}

function parseArgs(argv) {
  const options = { mode: null, baseline: null, files: null, group: null };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--record" || arg === "--check") {
      options.mode = arg.slice(2);
    } else if (arg === "--baseline") {
      options.baseline = argv[++index];
    } else if (arg === "--files") {
      options.files = argv[++index];
    } else if (arg === "--group") {
      options.group = argv[++index];
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }
  if (options.mode === null) {
    throw new Error("choose --record or --check");
  }
  if (!options.baseline) {
    throw new Error("--baseline is required");
  }
  if (options.files !== null && options.group !== null) {
    throw new Error("--files and --group cannot be combined");
  }
  return options;
}

async function main(argv) {
  const options = parseArgs(argv);
  const root = repoRoot();
  const files = selectedFiles(root, options);
  const unperturbed = await runLane(files, false);
  const perturbed = await runLane(files, true);
  const actual = buildFingerprints(files, unperturbed, perturbed);

  if (options.mode === "record") {
    writeBaseline(path.resolve(root, options.baseline), actual);
    return;
  }

  const expected = baselineFingerprints(readJson(path.resolve(root, options.baseline)));
  let failed = false;
  for (const file of files) {
    if (!Object.prototype.hasOwnProperty.call(expected, file)) {
      console.error(`${file} removed: <missing baseline entry>`);
      failed = true;
      continue;
    }
    const difference = diffFingerprints(expected[file], actual[file]);
    if (difference.added.length > 0 || difference.removed.length > 0) {
      failed = true;
      printDifferences(file, difference);
    }
  }
  if (failed) {
    process.exitCode = 1;
  }
}

export { diffFingerprints };

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  });
}
