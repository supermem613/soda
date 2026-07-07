import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { pal } from "../../src/git/pal.js";
import { makeEnv, runGitTrusted } from "./support/real-interop.js";

async function runGit(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<string> {
  const result = await runGitTrusted(args, cwd, env);
  assert.equal(result.status, 0, result.stderr || result.stdout);
  return result.stdout.trim();
}

test("sparse worktree operations materialize in-cone files and hide out-of-cone files", async () => {
  const tempRoot = mkdtempSync(join(tmpdir(), "sd-sparse-worktree-"));
  const repoDir = join(tempRoot, "repo");
  const worktreeDir = join(tempRoot, "wt");
  const env = makeEnv(tempRoot);

  mkdirSync(repoDir, { recursive: true });

  try {
    await runGit(["init"], repoDir, env);
    await runGit(["config", "user.name", "Test User"], repoDir, env);
    await runGit(["config", "user.email", "test@example.com"], repoDir, env);

    mkdirSync(join(repoDir, "src"), { recursive: true });
    mkdirSync(join(repoDir, "docs"), { recursive: true });
    writeFileSync(join(repoDir, "src", "keep.txt"), "keep\n", "utf8");
    writeFileSync(join(repoDir, "docs", "skip.txt"), "skip\n", "utf8");
    await runGit(["add", "."], repoDir, env);
    await runGit(["commit", "-m", "add files"], repoDir, env);

    const head = await runGit(["rev-parse", "HEAD"], repoDir, env);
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
