import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { runRunnerInProcess as runRunnerEntry } from "../run.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");

function escapeRegex(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

function writeTestFile(testDir: string, name: string, body: readonly string[]): string {
  const filePath = path.join(testDir, name);
  fs.writeFileSync(filePath, body.join(os.EOL));
  return filePath;
}

function createOutputCapture() {
  let stdout = "";
  let stderr = "";
  return {
    get stdout() {
      return stdout;
    },
    get stderr() {
      return stderr;
    },
    log(...args: readonly unknown[]) {
      stdout += `${args.map((arg) => String(arg)).join(" ")}\n`;
    },
    error(...args: readonly unknown[]) {
      stderr += `${args.map((arg) => String(arg)).join(" ")}\n`;
    },
    writeStdout(chunk: string | Uint8Array) {
      stdout += String(chunk);
      return true;
    },
    writeStderr(chunk: string | Uint8Array) {
      stderr += String(chunk);
      return true;
    },
  };
}

async function runRunner(args: readonly string[], envOverrides: NodeJS.ProcessEnv = {}) {
  const output = createOutputCapture();
  const result = await runRunnerEntry(args, {
    envOverrides: { ...process.env, SODA_TEST_PAL: "production", ...envOverrides },
    ...output,
  });
  return {
    status: result.status,
    stdout: output.stdout,
    stderr: output.stderr,
  };
}

const ansi = String.raw`\x1b\[[0-9;]*m`;
const ansiRegex = new RegExp(ansi, "g");
const coloredPassRegex = new RegExp(`${ansi}PASS${ansi}`);
const coloredFailRegex = new RegExp(`${ansi}FAIL${ansi}`);

function stripAnsi(value: string): string {
  return value.replace(ansiRegex, "");
}

describe("test runner", () => {
  it("runs e2e files without in-file node:test concurrency", async () => {
    const testDir = path.join(REPO_ROOT, "test", "e2e", `.runner-concurrency-${process.pid}`);
    const testFile = path.join(testDir, "concurrency-flag.test.ts");
    fs.mkdirSync(testDir, { recursive: true });
    fs.writeFileSync(
      testFile,
      [
        'import { test } from "node:test";',
        'import { strict as assert } from "node:assert";',
        'test("runner passes the e2e concurrency flag", () => {',
        '  assert.ok(process.execArgv.includes("--test-concurrency=false"));',
        '});',
        "",
      ].join(os.EOL),
    );

    try {
      const rel = path.relative(REPO_ROOT, testFile).split(path.sep).join("/");
      const run = await runRunner(["--mode", "default", rel]);

      assert.equal(run.status, 0, run.stderr || run.stdout);
    } finally {
      fs.rmSync(testDir, { recursive: true, force: true });
    }
  });

  it("runs default mode CLI tests in worker threads", async () => {
    const tempDir = fs.mkdtempSync(path.join(REPO_ROOT, "test", "unit", ".runner-worker-"));
    const testFile = writeTestFile(tempDir, "worker-thread.test.ts", [
      'import { test } from "node:test";',
      'import { strict as assert } from "node:assert";',
      'import { isMainThread } from "node:worker_threads";',
      'test("default mode executes in a worker thread", () => {',
      "  assert.equal(isMainThread, false);",
      "});",
      "",
    ]);

    try {
      const rel = path.relative(REPO_ROOT, testFile).split(path.sep).join("/");
      const run = await runRunner(["--mode", "default", rel]);

      assert.equal(run.status, 0, run.stderr || run.stdout);
    } finally {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("rejects invalid --runner values with exit status 2", async () => {
    const tempDir = fs.mkdtempSync(path.join(REPO_ROOT, "test", "unit", ".runner-invalid-"));
    const testFile = writeTestFile(tempDir, "invalid-runner.test.ts", [
      'import { test } from "node:test";',
      'test("noop", () => {});',
      "",
    ]);

    try {
      const rel = path.relative(REPO_ROOT, testFile).split(path.sep).join("/");
      const run = await runRunner(["--mode", "default", "--runner", "bogus", rel]);
      const combined = `${run.stdout}${run.stderr}`;

      assert.equal(run.status, 2, combined);
      assert.match(combined, /Usage:/);
      assert.match(combined, /--runner/);
      assert.match(combined, /Invalid value for --runner/);
    } finally {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("uses the child-process runner when explicitly requested", async () => {
    const tempDir = fs.mkdtempSync(path.join(REPO_ROOT, "test", "unit", ".runner-spawn-"));
    const testFile = writeTestFile(tempDir, "spawn-runner.test.ts", [
      'import { test } from "node:test";',
      'import { strict as assert } from "node:assert";',
      'import { isMainThread } from "node:worker_threads";',
      'test("explicit spawn fallback runs on the main thread", () => {',
      "  assert.equal(isMainThread, true);",
      "});",
      "",
    ]);

    try {
      const rel = path.relative(REPO_ROOT, testFile).split(path.sep).join("/");
      const run = await runRunner(["--mode", "default", "--runner", "spawn", rel]);

      assert.equal(run.status, 0, run.stderr || run.stdout);
    } finally {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("emits a quiet colored pass summary without raw TAP on success", async () => {
    const tempDir = fs.mkdtempSync(path.join(REPO_ROOT, "test", "unit", ".runner-output-"));
    const testFile = writeTestFile(tempDir, "pass.test.ts", [
      'import { test } from "node:test";',
      'import { strict as assert } from "node:assert";',
      'test("passes", () => {',
      "  assert.equal(1 + 1, 2);",
      "});",
      "",
    ]);

    try {
      const rel = path.relative(REPO_ROOT, testFile).split(path.sep).join("/");
      const run = await runRunner(["--mode", "default", rel]);
      const plain = stripAnsi(run.stdout);

      assert.equal(run.status, 0, run.stderr || run.stdout);
      assert.match(run.stdout, coloredPassRegex);
      assert.match(plain, /^PASS tests=1 files=1 pass=1 fail=0 skip=0 durationMs=\d+$/m);
      assert.doesNotMatch(plain, new RegExp(`^PASS ${escapeRegex(rel)}\\b`, "m"));
      assert.doesNotMatch(plain, /(^|\n)ok\s+\d+\s+-/m);
      assert.doesNotMatch(plain, /(^|\n)# tests\s+\d+/m);
    } finally {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("writes report JSON with totals and per-file details for default runs", async () => {
    const tempDir = fs.mkdtempSync(path.join(REPO_ROOT, "test", "unit", ".runner-report-"));
    const testFile = writeTestFile(tempDir, "report.test.ts", [
      'import { test } from "node:test";',
      'import { strict as assert } from "node:assert";',
      'test("records report data", () => {',
      "  assert.equal(1 + 1, 2);",
      "});",
      "",
    ]);
    const reportFile = path.join(tempDir, "report.json");

    try {
      const rel = path.relative(REPO_ROOT, testFile).split(path.sep).join("/");
      const run = await runRunner(["--mode", "default", "--report", reportFile, rel]);
      const report = JSON.parse(fs.readFileSync(reportFile, "utf8"));

      assert.equal(run.status, 0, run.stderr || run.stdout);
      assert.equal(report.totals.tests, 1);
      assert.equal(report.totals.pass, 1);
      assert.equal(report.totals.fail, 0);
      assert.equal(report.totals.skipped, 0);
      assert.deepEqual(report.patterns, [rel]);
      assert.equal(report.files[0].file, rel);
      assert.equal(report.files[0].code, 0);
      assert.equal(report.files[0].tests, 1);
      assert.equal(report.files[0].pass, 1);
      assert.equal(report.files[0].fail, 0);
      assert.equal(report.files[0].skipped, 0);
      assert.equal(report.files[0].testTimings[0].name, "records report data");
      assert.equal(report.files[0].testTimings[0].status, "pass");
      assert.equal(report.slowFiles[0].file, rel);
      assert.equal(report.slowTests[0].name, "records report data");
      assert.equal(report.slowTests[0].status, "pass");
    } finally {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("prints file progress for serial runs", async () => {
    const tempDir = fs.mkdtempSync(path.join(REPO_ROOT, "test", "unit", ".runner-output-"));
    const firstFile = writeTestFile(tempDir, "first.test.ts", [
      'import { test } from "node:test";',
      'test("first", () => {});',
      "",
    ]);
    const secondFile = writeTestFile(tempDir, "second.test.ts", [
      'import { test } from "node:test";',
      'test("second", () => {});',
      "",
    ]);

    try {
      const firstRel = path.relative(REPO_ROOT, firstFile).split(path.sep).join("/");
      const secondRel = path.relative(REPO_ROOT, secondFile).split(path.sep).join("/");
      const run = await runRunner(["--mode", "default", "--concurrency", "1", firstRel, secondRel]);
      const stderrPlain = stripAnsi(run.stderr);

      assert.equal(run.status, 0, run.stderr || run.stdout);
      assert.doesNotMatch(stripAnsi(run.stdout), /^# running /m);
      assert.match(stderrPlain, new RegExp(`# running 1/2 ${escapeRegex(firstRel)}`));
      assert.match(stderrPlain, new RegExp(`# running 2/2 ${escapeRegex(secondRel)}`));
    } finally {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("colors slow verbose entries and replays failure detail with annotations", async () => {
    const tempDir = fs.mkdtempSync(path.join(REPO_ROOT, "test", "unit", ".runner-output-"));
    const passingFile = writeTestFile(tempDir, "verbose-pass.test.ts", [
      'import { test } from "node:test";',
      'import { strict as assert } from "node:assert";',
      'test("passes", () => {',
      "  assert.equal(1 + 1, 2);",
      "});",
      "",
    ]);
    const timedFile = writeTestFile(tempDir, "timed-pass.test.ts", [
      'import { test } from "node:test";',
      'import { strict as assert } from "node:assert";',
      ...Array.from({ length: 12 }, (_, index) => [
        `test("timed pass ${String(index + 1).padStart(2, "0")}", () => {`,
        "  assert.equal(1 + 1, 2);",
        "});",
      ]).flat(),
      "",
    ]);
    const failingFile = writeTestFile(tempDir, "verbose-fail.test.ts", [
      'import { test } from "node:test";',
      'import { strict as assert } from "node:assert";',
      'test("fails", () => {',
      '  assert.fail("boom");',
      "});",
      "",
    ]);

    try {
      const passRel = path.relative(REPO_ROOT, passingFile).split(path.sep).join("/");
      const timedRel = path.relative(REPO_ROOT, timedFile).split(path.sep).join("/");
      const failRel = path.relative(REPO_ROOT, failingFile).split(path.sep).join("/");
      const quietRun = await runRunner(["--mode", "default", passRel]);
      const quietPlain = stripAnsi(quietRun.stdout);
      assert.equal(quietRun.status, 0, quietRun.stderr || quietRun.stdout);
      assert.doesNotMatch(quietPlain, /^# Slowest files$/m);

      const timedRun = await runRunner(["--mode", "default", timedRel]);
      const timedPlain = stripAnsi(timedRun.stdout);
      assert.equal(timedRun.status, 0, timedRun.stderr || timedRun.stdout);
      assert.match(timedPlain, /^# Slowest tests$/m);
      const slowRows = timedPlain
        .split(/\r?\n/)
        .slice(timedPlain.split(/\r?\n/).findIndex((line) => line === "# Slowest tests") + 1)
        .filter((line) => /^#\s+\d+\.\d+s\s+/.test(line));
      assert.equal(slowRows.length, 10);
      const durations = slowRows.map((line) => Number(line.match(/^#\s+(\d+\.\d+)s\s+/)?.[1]));
      assert.deepEqual(durations, [...durations].sort((a, b) => b - a));

      const verboseRun = await runRunner(["--mode", "default", "--verbose", passRel]);
      const verbosePlain = stripAnsi(verboseRun.stdout);
      assert.equal(verboseRun.status, 0, verboseRun.stderr || verboseRun.stdout);
      assert.match(verbosePlain, /^# Slowest files$/m);
      assert.match(verbosePlain, /^# Slowest tests$/m);
      assert.match(verboseRun.stdout, new RegExp(`${ansi}#\\s+\\d+\\.\\d+s\\s+test/unit/\\.runner-output-.*verbose-pass\\.test\\.ts`));

      const failRun = await runRunner(["--mode", "default", failRel]);
      const failPlain = stripAnsi(failRun.stdout);
      assert.equal(failRun.status, 1, failRun.stderr || failRun.stdout);
      assert.match(failRun.stdout, coloredFailRegex);
      assert.match(failPlain, new RegExp(`^FAIL ${escapeRegex(failRel)}   failed=1   total=1   durationMs=\\d+$`, "m"));
      assert.match(failPlain, /not ok\s+\d+\s+-\s+fails/m);
      assert.match(failPlain, /::error file=/m);
      assert.match(failPlain, new RegExp(`::error file=${escapeRegex(failRel)},line=\\d+,col=\\d+,title=fails::`));
      assert.match(failPlain, /boom/);
    } finally {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  });
});
