import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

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

function runRunner(args: readonly string[], envOverrides: NodeJS.ProcessEnv = {}) {
  return spawnSync(process.execPath, ["test/run.mjs", ...args], {
    cwd: REPO_ROOT,
    encoding: "utf8",
    env: { ...process.env, SODA_TEST_PAL: "production", ...envOverrides },
  });
}

describe("test runner", () => {
  it("runs e2e files without in-file node:test concurrency", () => {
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
      const run = runRunner([rel]);

      assert.equal(run.status, 0, run.stderr || run.stdout);
    } finally {
      fs.rmSync(testDir, { recursive: true, force: true });
    }
  });

  it("emits compact pass output without raw TAP on success", () => {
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
      const run = runRunner(["--mode", "default", rel]);

      assert.equal(run.status, 0, run.stderr || run.stdout);
      assert.match(run.stdout, new RegExp(`^PASS ${escapeRegex(rel)}   tests=1   durationMs=\\d+$`, "m"));
      assert.doesNotMatch(run.stdout, /(^|\n)ok\s+\d+\s+-/m);
      assert.doesNotMatch(run.stdout, /(^|\n)# tests\s+\d+/m);
    } finally {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("gates verbose diagnostics and replays failure detail with annotations", () => {
    const tempDir = fs.mkdtempSync(path.join(REPO_ROOT, "test", "unit", ".runner-output-"));
    const passingFile = writeTestFile(tempDir, "verbose-pass.test.ts", [
      'import { test } from "node:test";',
      'import { strict as assert } from "node:assert";',
      'test("passes", () => {',
      "  assert.equal(1 + 1, 2);",
      "});",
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
      const failRel = path.relative(REPO_ROOT, failingFile).split(path.sep).join("/");
      const quietRun = runRunner(["--mode", "default", passRel]);
      assert.equal(quietRun.status, 0, quietRun.stderr || quietRun.stdout);
      assert.doesNotMatch(quietRun.stdout, /^# Slowest files$/m);
      assert.doesNotMatch(quietRun.stdout, /^# Slowest tests$/m);

      const verboseRun = runRunner(["--mode", "default", "--verbose", passRel]);
      assert.equal(verboseRun.status, 0, verboseRun.stderr || verboseRun.stdout);
      assert.match(verboseRun.stdout, /^# Slowest files$/m);
      assert.match(verboseRun.stdout, /^# Slowest tests$/m);

      const failRun = runRunner(["--mode", "default", failRel]);
      assert.equal(failRun.status, 1, failRun.stderr || failRun.stdout);
      assert.match(failRun.stdout, new RegExp(`^FAIL ${escapeRegex(failRel)}   failed=1   total=1   durationMs=\\d+$`, "m"));
      assert.match(failRun.stdout, /not ok\s+\d+\s+-\s+fails/m);
      assert.match(failRun.stdout, /::error file=/m);
      assert.match(failRun.stdout, new RegExp(`::error file=${escapeRegex(failRel)},line=\\d+,col=\\d+,title=fails::`));
      assert.match(failRun.stdout, /boom/);
    } finally {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  });
});
