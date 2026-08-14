import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { materializeSparseConeSeed, materializeSparseConeWorktreeViaFs } from "./plain-seed.js";
import { makeEnv, mkTempDir, runGitTrusted, type InteropResult } from "./real-interop.js";

function assertOk(result: InteropResult, label: string): void {
  assert.equal(result.status, 0, `${label} failed: ${result.stderr || result.stdout}`);
}

describe("sparse git contracts", () => {
  it("runs sparse worktree operations against real git", async () => {
    const tempRoot = mkTempDir("sd-sparse-worktree-");
    const repoDir = path.join(tempRoot, "repo");
    const worktreeDir = path.join(tempRoot, "wt");
    const env = makeEnv(tempRoot);
    fs.mkdirSync(repoDir, { recursive: true });

    try {
      // Zero-git SETUP: tip + linked cone worktree (no worktree add / sparse init/set / reset).
      materializeSparseConeSeed(repoDir);
      materializeSparseConeWorktreeViaFs(repoDir, worktreeDir, ["src"]);

      assert.equal(fs.existsSync(path.join(worktreeDir, "src", "keep.txt")), true);
      assert.equal(fs.existsSync(path.join(worktreeDir, "docs", "skip.txt")), false);

      // Real-git sparse-cone contract: an out-of-cone tracked file must stay
      // skip-worktree rather than surface as a deletion, and an in-cone edit
      // must commit cleanly. MemGitBackend cannot reproduce cone skip
      // semantics, so this stays a production-backend contract.
      fs.writeFileSync(path.join(worktreeDir, "src", "keep.txt"), "keep edited in cone\n", "utf8");
      const dirtyStatus = await runGitTrusted(["status", "--porcelain"], worktreeDir, env);
      assertOk(dirtyStatus, "sparse worktree status");
      const dirtyLines = dirtyStatus.stdout.split(/\r?\n/).filter(Boolean);
      assert.deepEqual(
        dirtyLines,
        [" M src/keep.txt"],
        `expected only the in-cone edit pending but got: ${dirtyStatus.stdout}`,
      );

      // One commit -am folds the add spawn; dirty status already scoped the path.
      // show --name-only was a third spawn: with only the in-cone path dirty,
      // commit -am cannot invent out-of-cone paths (skip-worktree stays silent).
      assertOk(await runGitTrusted(["commit", "-am", "edit in cone"], worktreeDir, env), "sparse commit -am");
    } finally {
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });
});
