import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { realRunCheck } from "../../src/platform/proc.js";

function findRepoRoot(start: string): string {
  let dir = start;
  for (;;) {
    if (fs.existsSync(path.join(dir, "package.json")) && fs.existsSync(path.join(dir, "test", "run.mjs"))) {
      return dir;
    }
    const parent = path.dirname(dir);
    if (parent === dir) {
      throw new Error("repo root not found from " + start);
    }
    dir = parent;
  }
}

describe("runner report path", () => {
  it("writes a relative --report against the original cwd", () => {
    const here = path.dirname(fileURLToPath(import.meta.url));
    const repoRoot = findRepoRoot(here);
    const runner = path.join(repoRoot, "test", "run.mjs");
    const rel = path.join("test-results", `rc-report-path-guard-${process.pid}.json`);
    const atRoot = path.join(repoRoot, rel);
    fs.rmSync(atRoot, { force: true });
    try {
      const res = realRunCheck(
        process.execPath,
        [
          runner,
          "--report",
          rel,
          "--budgets",
          path.join(repoRoot, "test", "perf-budgets.json"),
          "test/component/atomic-write.test.ts",
        ],
        repoRoot,
      );
      assert.equal(res.status, 0, `runner exited ${res.status}\n${res.stderr}`);
      assert.equal(fs.existsSync(atRoot), true, `report must be written at original cwd (${atRoot})`);
    } finally {
      fs.rmSync(atRoot, { force: true });
    }
  });
});
