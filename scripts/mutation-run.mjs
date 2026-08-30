import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";
import { prepareCompiledTests } from "./prepare-compiled-tests.mjs";
import { isObjectOrNull, isRuntimeString } from "./runtime-type.mjs";

function isPlainObject(value) {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}

function usage(log) {
  log("Usage:");
  log("  node scripts/mutation-run.mjs --id <id> --source <file> --find <text> --replace <text> --test <file> [--name <title>] [--occurrence <n>]");
  log("  node scripts/mutation-run.mjs --catalog <file.json>");
}

export function countOccurrences(source, find) {
  if (!isRuntimeString(source) || !isRuntimeString(find) || find.length === 0) {
    throw new Error("find must be a nonempty string");
  }
  let count = 0;
  let from = 0;
  while (from < source.length) {
    const index = source.indexOf(find, from);
    if (index === -1) {
      break;
    }
    count += 1;
    from = index + find.length;
  }
  return count;
}

export function applyExactReplace(source, find, replace, occurrence) {
  if (!isRuntimeString(replace)) {
    throw new Error("replace must be a string");
  }
  const count = countOccurrences(source, find);
  if (occurrence === null || occurrence === undefined) {
    if (count !== 1) {
      throw new Error(`find must occur exactly once, found ${count}`);
    }
    const index = source.indexOf(find);
    return `${source.slice(0, index)}${replace}${source.slice(index + find.length)}`;
  }
  if (!Number.isInteger(occurrence) || occurrence < 1) {
    throw new Error("occurrence must be a 1-based integer");
  }
  if (occurrence > count) {
    throw new Error(`occurrence ${occurrence} exceeds find count ${count}`);
  }
  let seen = 0;
  let from = 0;
  while (seen < occurrence) {
    const index = source.indexOf(find, from);
    seen += 1;
    if (seen === occurrence) {
      return `${source.slice(0, index)}${replace}${source.slice(index + find.length)}`;
    }
    from = index + find.length;
  }
  throw new Error("internal replace miss");
}

const VSCODE_GENERATED_CORE = "extensions/vscode/src/generated/sodaCore.ts";

export function isVscodeGeneratedCore(sourceFile) {
  if (!isRuntimeString(sourceFile)) {
    return false;
  }
  return sourceFile.replaceAll("\\", "/").endsWith(VSCODE_GENERATED_CORE);
}

export function parseRunnerReport(raw) {
  if (!isRuntimeString(raw)) {
    throw new Error("runner report must be a string");
  }
  const parsed = /* SAFETY: JSON.parse of the soda test runner report file. */ JSON.parse(raw);
  if (!isPlainObject(parsed) || !Array.isArray(parsed.files)) {
    throw new Error("runner report needs a files array");
  }
  return parsed;
}

export function collectReportTimings(report) {
  if (!isPlainObject(report) || !Array.isArray(report.files)) {
    return [];
  }
  const timings = [];
  for (const file of report.files) {
    if (!isPlainObject(file) || !Array.isArray(file.testTimings)) {
      continue;
    }
    for (const timing of file.testTimings) {
      if (isPlainObject(timing) && isRuntimeString(timing.name) && isRuntimeString(timing.status)) {
        timings.push({ name: timing.name, status: timing.status });
      }
    }
  }
  return timings;
}

export function scoreNamedRun(name, exitCode, testTimings) {
  if (!isRuntimeString(name) || name.length === 0) {
    if (exitCode === 0) {
      return { status: "survived" };
    }
    return { status: "killed", exitCode };
  }
  if (!Array.isArray(testTimings)) {
    return { status: "run-error", error: "named mutant needs testTimings from the runner report" };
  }
  const named = testTimings.filter((timing) => isPlainObject(timing) && timing.name === name);
  if (named.length === 0) {
    return { status: "run-error", error: `named test not in report: ${name}` };
  }
  if (named.some((timing) => timing.status === "fail")) {
    return { status: "killed", exitCode: exitCode ?? 1 };
  }
  return { status: "survived" };
}

function requireFlagValue(argv, index, flag) {
  const value = argv[index];
  if (!isRuntimeString(value) || value.startsWith("--")) {
    throw new Error(`${flag} requires a value`);
  }
  return value;
}

export function parseArgv(argv) {
  let catalogPath = null;
  let id = null;
  let sourceFile = null;
  let find = null;
  let replace = null;
  let name = undefined;
  let occurrence = null;
  const tests = [];

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--help" || arg === "-h") {
      return { mode: "help", mutants: [] };
    }
    if (arg === "--catalog") {
      i += 1;
      catalogPath = requireFlagValue(argv, i, "--catalog");
      continue;
    }
    if (arg === "--id") {
      i += 1;
      id = requireFlagValue(argv, i, "--id");
      continue;
    }
    if (arg === "--source") {
      i += 1;
      sourceFile = requireFlagValue(argv, i, "--source");
      continue;
    }
    if (arg === "--find") {
      i += 1;
      find = requireFlagValue(argv, i, "--find");
      continue;
    }
    if (arg === "--replace") {
      i += 1;
      replace = requireFlagValue(argv, i, "--replace");
      continue;
    }
    if (arg === "--test") {
      i += 1;
      tests.push(requireFlagValue(argv, i, "--test"));
      continue;
    }
    if (arg === "--name") {
      i += 1;
      name = requireFlagValue(argv, i, "--name");
      continue;
    }
    if (arg === "--occurrence") {
      i += 1;
      const raw = requireFlagValue(argv, i, "--occurrence");
      occurrence = Number(raw);
      if (!Number.isInteger(occurrence) || occurrence < 1) {
        throw new Error("--occurrence must be a 1-based integer");
      }
      continue;
    }
    throw new Error(`Unknown option: ${arg}`);
  }

  if (catalogPath !== null) {
    if (id !== null || sourceFile !== null || find !== null || replace !== null || tests.length > 0) {
      throw new Error("--catalog cannot mix with inline mutant flags");
    }
    return { mode: "catalog", catalogPath, mutants: [] };
  }

  if (!isRuntimeString(id) || !isRuntimeString(sourceFile) || !isRuntimeString(find) || !isRuntimeString(replace) || tests.length === 0) {
    throw new Error("inline mutant requires --id --source --find --replace and at least one --test");
  }

  return {
    mode: "inline",
    mutants: [
      {
        id,
        sourceFile,
        find,
        replace,
        occurrence,
        tests,
        name,
      },
    ],
  };
}

function validateMutant(value, index) {
  if (!isPlainObject(value)) {
    throw new Error(`catalog mutant ${index} must be an object`);
  }
  const { id, sourceFile, find, replace, tests, name, occurrence } = value;
  if (!isRuntimeString(id) || !isRuntimeString(sourceFile) || !isRuntimeString(find) || !isRuntimeString(replace)) {
    throw new Error(`catalog mutant ${index} needs string id, sourceFile, find, and replace`);
  }
  if (!Array.isArray(tests) || tests.length === 0 || !tests.every((entry) => isRuntimeString(entry))) {
    throw new Error(`catalog mutant ${index} needs a nonempty string tests array`);
  }
  if (name !== undefined && !isRuntimeString(name)) {
    throw new Error(`catalog mutant ${index} name must be a string`);
  }
  if (occurrence !== undefined && occurrence !== null && (!Number.isInteger(occurrence) || occurrence < 1)) {
    throw new Error(`catalog mutant ${index} occurrence must be a 1-based integer`);
  }
  return { id, sourceFile, find, replace, occurrence: occurrence ?? null, tests, name };
}

export function loadCatalog(file) {
  const parsed = JSON.parse(readFileSync(file, "utf8"));
  if (!isPlainObject(parsed) || !Array.isArray(parsed.mutants)) {
    throw new Error("catalog must have a mutants array");
  }
  return parsed.mutants.map((mutant, index) => validateMutant(mutant, index));
}

export async function executeMutant(mutant, readFile, writeFile, rebuild, runTests) {
  if (isVscodeGeneratedCore(mutant.sourceFile)) {
    return {
      id: mutant.id,
      status: "apply-error",
      error: "vscode generated sodaCore is blocked from mutation",
    };
  }
  const original = await readFile(mutant.sourceFile);
  let applied;
  try {
    applied = applyExactReplace(original, mutant.find, mutant.replace, mutant.occurrence ?? null);
  } catch (error) {
    return {
      id: mutant.id,
      status: "apply-error",
      error: error instanceof Error ? error.message : String(error),
    };
  }

  await writeFile(mutant.sourceFile, applied);
  try {
    try {
      await rebuild();
    } catch (error) {
      return {
        id: mutant.id,
        status: "rebuild-error",
        error: error instanceof Error ? error.message : String(error),
      };
    }
    let result;
    try {
      result = await runTests(mutant.tests, mutant.name);
    } catch (error) {
      return {
        id: mutant.id,
        status: "run-error",
        error: error instanceof Error ? error.message : String(error),
      };
    }
    const scored = scoreNamedRun(mutant.name, result.exitCode, result.testTimings);
    return {
      id: mutant.id,
      durationMs: result.durationMs,
      ...scored,
    };
  } finally {
    await writeFile(mutant.sourceFile, original);
  }
}

function spawnNode(root, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, args, {
      cwd: root,
      stdio: ["ignore", "ignore", "ignore"],
    });
    const startedAt = Date.now();
    child.once("error", reject);
    child.once("exit", (code, signal) => {
      if (signal) {
        reject(new Error(`process terminated with signal ${signal}`));
        return;
      }
      resolve({
        exitCode: code ?? 1,
        durationMs: Date.now() - startedAt,
      });
    });
  });
}

export async function runCatalog(root, mutants) {
  const results = [];
  for (const mutant of mutants) {
    const sourcePath = path.resolve(root, mutant.sourceFile);
    const result = await executeMutant(
      { ...mutant, sourceFile: sourcePath },
      async (file) => readFileSync(file, "utf8"),
      async (file, contents) => {
        writeFileSync(file, contents, "utf8");
      },
      async () => {
        await prepareCompiledTests(root);
      },
      async (tests, name) => {
        const runner = path.join(root, "test-results", "compiled", "test", "run.mjs");
        const reportDir = mkdtempSync(path.join(os.tmpdir(), "soda-mutation-report-"));
        const reportPath = path.join(reportDir, "report.json");
        try {
          const args = [runner, "--precompiled", "--report", reportPath, ...tests];
          if (isRuntimeString(name)) {
            args.push("--name", name);
          }
          const spawned = await spawnNode(root, args);
          let testTimings = [];
          try {
            testTimings = collectReportTimings(parseRunnerReport(readFileSync(reportPath, "utf8")));
          } catch {
            testTimings = [];
          }
          return { ...spawned, testTimings };
        } finally {
          rmSync(reportDir, { recursive: true, force: true });
        }
      },
    );
    results.push(result);
  }
  return results;
}

async function main(argv) {
  const parsed = parseArgv(argv);
  if (parsed.mode === "help") {
    usage(console.error);
    return 0;
  }
  const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  const mutants = parsed.mode === "catalog"
    ? loadCatalog(path.resolve(root, parsed.catalogPath))
    : parsed.mutants;
  const results = await runCatalog(root, mutants);
  process.stdout.write(`${JSON.stringify({ ok: true, mutants: results }, null, 2)}\n`);
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main(process.argv.slice(2)).then((code) => {
    process.exitCode = code;
  }).catch((error) => {
    console.error(error instanceof Error ? error.message : error);
    process.exitCode = 2;
  });
}
