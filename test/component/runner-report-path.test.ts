import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { realRunCheck } from "../../src/platform/proc.js";

function findRepoRoot(start: string): string {
  let dir = start;
  for (;;) {
    if (fs.existsSync(path.join(dir, "package.json")) && fs.existsSync(path.join(dir, "test-results", "compiled", "test", "run.mjs"))) {
      return dir;
    }
    const parent = path.dirname(dir);
    if (parent === dir) {
      throw new Error("repo root not found from " + start); 
    }
    dir = parent;
  }
}

describe("precompiled runner report path", () => {
  it("writes a relative --report against the original cwd, not the compiled root", () => {
    const here = path.dirname(fileURLToPath(import.meta.url));
    const repoRoot = findRepoRoot(here);
    const runner = path.join(repoRoot, "test-results", "compiled", "test", "run.mjs");
    const rel = path.join("test-results", `rc-report-path-guard-${process.pid}.json`);
    const atRoot = path.join(repoRoot, rel);
    const atCompiled = path.join(repoRoot, "test-results", "compiled", rel);
    for (const p of [atRoot, atCompiled]) {
      fs.rmSync(p, { force: true }); 
    }
    try {
      const res = realRunCheck(process.execPath, [runner, "--precompiled", "--report", rel, "--budgets", path.join(repoRoot, "test", "perf-budgets.json"), "test/component/atomic-write.test.js"], repoRoot);
      assert.equal(res.status, 0, `runner exited ${res.status}\n${res.stderr}`);
      assert.equal(fs.existsSync(atRoot), true, `report must be written at original cwd (${atRoot}); compiled-root copy exists=${fs.existsSync(atCompiled)}`);
    } finally {
      for (const p of [atRoot, atCompiled]) {
        fs.rmSync(p, { force: true }); 
      }
    }
  });
});
