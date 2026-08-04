import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

type RecordValue = Record<string, unknown>;

export interface NormalizedPilotReport {
  testCounts: {
    total: number;
    passed: number;
    failed: number;
    skipped: number;
  };
  spawnCounts: {
    parent: number;
    descendant: number;
  };
  gitCalls: Array<{
    order: number;
    argv: string[];
    stateId: unknown;
    outputId: unknown;
    key: unknown;
    status: unknown;
    stdoutBytes: unknown;
    stderrBytes: unknown;
    origin: unknown;
    builder: unknown;
  }>;
}

function asRecord(value: unknown): RecordValue {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? value as RecordValue
    : {};
}

function asNumber(value: unknown, fallback = 0): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

function firstRecordValue(record: RecordValue, ...keys: string[]): unknown {
  for (const key of keys) {
    if (record[key] !== undefined) {
      return record[key];
    }
  }
  return undefined;
}

function selectedReportFile(report: RecordValue): RecordValue {
  const files = report.files;
  if (Array.isArray(files) && files.length > 0) {
    return asRecord(files[0]);
  }
  return report;
}

function projectTestCounts(report: RecordValue): NormalizedPilotReport["testCounts"] {
  const source = asRecord(report.testCounts);
  const totals = asRecord(report.totals);
  const counts = Object.keys(source).length > 0 ? source : Object.keys(totals).length > 0 ? totals : report;
  const total = asNumber(firstRecordValue(counts, "total", "tests"));
  const passed = asNumber(firstRecordValue(counts, "passed", "pass"));
  const failed = asNumber(firstRecordValue(counts, "failed", "fail"));
  const skippedValue = firstRecordValue(counts, "skipped");
  const skipped = skippedValue === undefined
    ? Math.max(0, total - passed - failed)
    : asNumber(skippedValue);
  return { total, passed, failed, skipped };
}

function projectSpawnCounts(report: RecordValue): NormalizedPilotReport["spawnCounts"] {
  const source = asRecord(report.spawnCounts);
  return {
    parent: asNumber(firstRecordValue(source, "parent") ?? firstRecordValue(report, "parent", "gitSpawns", "parentGitSpawns")),
    descendant: asNumber(
      firstRecordValue(source, "descendant")
        ?? firstRecordValue(report, "descendant", "descendantGitSpawns", "descendantSpawnCount"),
    ),
  };
}

function projectGitCalls(report: RecordValue): NormalizedPilotReport["gitCalls"] {
  const calls = Array.isArray(report.gitCalls)
    ? report.gitCalls
    : Array.isArray(report.parentGitCalls)
      ? report.parentGitCalls
      : [];
  return calls.map((value, index) => {
    const call = asRecord(value);
    return {
      order: asNumber(call.order, index),
      argv: Array.isArray(call.argv) ? call.argv.map((argument) => String(argument)) : [],
      stateId: call.stateId,
      outputId: call.outputId,
      key: call.key,
      status: call.status,
      stdoutBytes: call.stdoutBytes,
      stderrBytes: call.stderrBytes,
      origin: call.origin,
      builder: call.builder ?? null,
    };
  });
}

export function normalizePilotReport(report: unknown): NormalizedPilotReport {
  const selected = selectedReportFile(asRecord(report));
  return {
    testCounts: projectTestCounts(selected),
    spawnCounts: projectSpawnCounts(selected),
    gitCalls: projectGitCalls(selected),
  };
}

function sameArray(left: readonly unknown[], right: readonly unknown[]): boolean {
  return left.length === right.length && left.every((value, index) => value === right[index]);
}

function sameCalls(left: NormalizedPilotReport["gitCalls"][number], right: NormalizedPilotReport["gitCalls"][number]): boolean {
  return left.order === right.order
    && sameArray(left.argv, right.argv)
    && left.stateId === right.stateId
    && left.outputId === right.outputId
    && left.key === right.key
    && left.status === right.status
    && left.stdoutBytes === right.stdoutBytes
    && left.stderrBytes === right.stderrBytes
    && left.origin === right.origin
    && left.builder === right.builder;
}

export function comparePilotReport(expected: unknown, actual: unknown): void {
  const left = normalizePilotReport(expected);
  const right = normalizePilotReport(actual);

  if (
    left.testCounts.total !== right.testCounts.total
    || left.testCounts.passed !== right.testCounts.passed
    || left.testCounts.failed !== right.testCounts.failed
    || left.testCounts.skipped !== right.testCounts.skipped
  ) {
    throw new Error("test count mismatch");
  }
  if (
    left.spawnCounts.parent !== right.spawnCounts.parent
    || left.spawnCounts.descendant !== right.spawnCounts.descendant
  ) {
    throw new Error("spawn count mismatch");
  }
  if (left.gitCalls.length !== right.gitCalls.length) {
    throw new Error("git call count mismatch");
  }

  for (let index = 0; index < left.gitCalls.length; index += 1) {
    const expectedCall = left.gitCalls[index];
    const actualCall = right.gitCalls[index];
    if (expectedCall.order !== actualCall.order) {
      throw new Error("git call order mismatch");
    }
    if (!sameArray(expectedCall.argv, actualCall.argv)) {
      throw new Error("git argv mismatch");
    }
    if (expectedCall.stateId !== actualCall.stateId) {
      throw new Error("git state mismatch");
    }
    if (expectedCall.outputId !== actualCall.outputId) {
      throw new Error("git output id mismatch");
    }
    if (expectedCall.key !== actualCall.key) {
      throw new Error("git key mismatch");
    }
    if (expectedCall.status !== actualCall.status) {
      throw new Error("git status mismatch");
    }
    if (
      expectedCall.stdoutBytes !== actualCall.stdoutBytes
      || expectedCall.stderrBytes !== actualCall.stderrBytes
    ) {
      throw new Error("git output mismatch");
    }
    if (expectedCall.origin !== actualCall.origin) {
      throw new Error("git origin mismatch");
    }
    if (expectedCall.builder !== actualCall.builder) {
      throw new Error("git builder mismatch");
    }
    if (!sameCalls(expectedCall, actualCall)) {
      throw new Error("git call mismatch");
    }
  }
}

interface CliOptions {
  command: "capture" | "check";
  file: string;
  destination: string;
}

function parseCliArgs(args: readonly string[]): CliOptions {
  if (args.length !== 5 || (args[0] !== "capture" && args[0] !== "check") || args[1] !== "--file") {
    throw new Error("usage: capture --file <test.ts> --out <baseline.json> | check --file <test.ts> --baseline <baseline.json>");
  }
  const command = args[0];
  const file = args[2];
  const destinationFlag = args[3];
  const destination = args[4];
  const expectedFlag = command === "capture" ? "--out" : "--baseline";
  if (file.length === 0 || destinationFlag !== expectedFlag || destination.length === 0) {
    throw new Error("usage: capture --file <test.ts> --out <baseline.json> | check --file <test.ts> --baseline <baseline.json>");
  }
  return { command, file, destination };
}

function runNodeScript(script: string, args: readonly string[]): void {
  const result = spawnSync(process.execPath, [script, ...args], {
    cwd: process.cwd(),
    env: process.env,
    shell: false,
    stdio: ["ignore", "pipe", "pipe"],
    encoding: "utf8",
  });
  const output = `${result.stdout ?? ""}${result.stderr ?? ""}`.trim();
  if (result.error) {
    throw new Error(output || result.error.message);
  }
  if (result.signal) {
    throw new Error(output || `${script} terminated with signal ${result.signal}`);
  }
  if (result.status !== 0) {
    throw new Error(output || `${script} exited with code ${String(result.status)}`);
  }
}

function runPilotTest(file: string, reportPath: string): void {
  runNodeScript("scripts/build-src.mjs", []);
  runNodeScript("scripts/prepare-compiled-tests.mjs", []);
  runNodeScript("test-results/compiled/test/run.mjs", [
    "--precompiled",
    file,
    "--report",
    reportPath,
  ]);
}

async function runCli(options: CliOptions): Promise<void> {
  const temporaryDirectory = mkdtempSync(join(tmpdir(), "soda-pilot-parity-"));
  const temporaryReport = join(temporaryDirectory, "report.json");
  try {
    runPilotTest(options.file, temporaryReport);
    const normalized = normalizePilotReport(JSON.parse(readFileSync(temporaryReport, "utf8")));
    if (options.command === "capture") {
      mkdirSync(dirname(options.destination), { recursive: true });
      writeFileSync(options.destination, `${JSON.stringify(normalized, null, 2)}\n`, "utf8");
    } else {
      comparePilotReport(JSON.parse(readFileSync(options.destination, "utf8")), normalized);
    }
  } finally {
    rmSync(temporaryDirectory, { recursive: true, force: true });
  }
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) {
  try {
    await runCli(parseCliArgs(process.argv.slice(2)));
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
