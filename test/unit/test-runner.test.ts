import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = path.resolve(HERE, "..", "..");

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
      const run = spawnSync(process.execPath, ["test/run.mjs", rel], {
        cwd: REPO_ROOT,
        encoding: "utf8",
        // Pin the production PAL so this runner self-test exercises the
        // unfiltered file-discovery path regardless of the PAL the outer suite
        // runs under. On the memory PAL run.mjs filters to the curated corpus,
        // which would reject this temp fixture file.
        env: { ...process.env, SODA_TEST_PAL: "production" },
      });

      assert.equal(run.status, 0, run.stderr || run.stdout);
    } finally {
      fs.rmSync(testDir, { recursive: true, force: true });
    }
  });
});
