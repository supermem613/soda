import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { pal } from "../../src/git/pal.js";

function runGit(args: string[], cwd: string): string {
  return execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
}

test("sparse worktree operations materialize in-cone files and hide out-of-cone files", () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "sd-sparse-worktree-"));
  const repoDir = join(tempRoot, "repo");
  const worktreeDir = join(tempRoot, "wt");

  mkdirSync(repoDir, { recursive: true });

  try {
    runGit(["init"], repoDir);
    runGit(["config", "user.name", "Test User"], repoDir);
    runGit(["config", "user.email", "test@example.com"], repoDir);

    mkdirSync(join(repoDir, "src"), { recursive: true });
    mkdirSync(join(repoDir, "docs"), { recursive: true });
    writeFileSync(join(repoDir, "src", "keep.txt"), "keep\n", "utf8");
    writeFileSync(join(repoDir, "docs", "skip.txt"), "skip\n", "utf8");
    runGit(["add", "."], repoDir);
    runGit(["commit", "-m", "add files"], repoDir);

    const head = runGit(["rev-parse", "HEAD"], repoDir);
    const addResult = pal.worktree.addNoCheckout(worktreeDir, head, repoDir);
    assert.equal(addResult.status, 0, addResult.stderr);

    const initResult = pal.worktree.sparseCheckoutInitCone(worktreeDir);
    assert.equal(initResult.status, 0, initResult.stderr);

    const setResult = pal.worktree.sparseCheckoutSet(["src"], worktreeDir);
    assert.equal(setResult.status, 0, setResult.stderr);

    assert.equal(existsSync(join(worktreeDir, "src", "keep.txt")), true);
    assert.equal(existsSync(join(worktreeDir, "docs", "skip.txt")), false);
  } finally {
    rmSync(tempRoot, { recursive: true, force: true });
  }
});
