// AUDIT KEEP_REAL_GIT: real sparse-cone skip-worktree; MemGit cannot reproduce
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { pal } from "../../../src/git/pal.js";
import { makeEnv, mkTempDir, runGitTrusted, type InteropResult } from "./real-interop.js";

function assertOk(result: InteropResult, label: string): void {
  assert.equal(result.status, 0, `${label} failed: ${result.stderr || result.stdout}`);
}

async function runTrustedGitText(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<string> {
  const result = await runGitTrusted(args, cwd, env);
  assertOk(result, `git ${args.join(" ")}`);
  return result.stdout.trim();
}

describe("sparse git contracts", () => {
  it("runs sparse worktree operations against real git", async () => {
    const tempRoot = mkTempDir("sd-sparse-worktree-");
    const repoDir = path.join(tempRoot, "repo");
    const worktreeDir = path.join(tempRoot, "wt");
    const env = makeEnv(tempRoot);
    fs.mkdirSync(repoDir, { recursive: true });

    try {
      await runTrustedGitText(["init"], repoDir, env);
      await runTrustedGitText(["config", "user.name", "Test User"], repoDir, env);
      await runTrustedGitText(["config", "user.email", "test@example.com"], repoDir, env);

      fs.mkdirSync(path.join(repoDir, "src"), { recursive: true });
      fs.mkdirSync(path.join(repoDir, "docs"), { recursive: true });
      fs.writeFileSync(path.join(repoDir, "src", "keep.txt"), "keep\n", "utf8");
      fs.writeFileSync(path.join(repoDir, "docs", "skip.txt"), "skip\n", "utf8");
      await runTrustedGitText(["add", "."], repoDir, env);
      await runTrustedGitText(["commit", "-m", "add files"], repoDir, env);

      const head = await runTrustedGitText(["rev-parse", "HEAD"], repoDir, env);
      const addResult = pal.worktree.addNoCheckout(worktreeDir, head, repoDir);
      assert.equal(addResult.status, 0, addResult.stderr);

      const initResult = pal.worktree.sparseCheckoutInitCone(worktreeDir);
      assert.equal(initResult.status, 0, initResult.stderr);

      const setResult = pal.worktree.sparseCheckoutSet(["src"], worktreeDir);
      assert.equal(setResult.status, 0, setResult.stderr);

      assert.equal(fs.existsSync(path.join(worktreeDir, "src", "keep.txt")), true);
      assert.equal(fs.existsSync(path.join(worktreeDir, "docs", "skip.txt")), false);

      // Real-git sparse-cone contract: an out-of-cone tracked file must stay
      // skip-worktree rather than surface as a deletion, so a clean cone
      // reports no pending changes and a commit of an in-cone edit contains
      // exactly the in-cone path. MemGitBackend cannot reproduce cone skip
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

      await runTrustedGitText(["add", "src/keep.txt"], worktreeDir, env);
      await runTrustedGitText(["commit", "-m", "edit in cone"], worktreeDir, env);

      const committedFiles = await runTrustedGitText(["show", "--name-only", "--format=", "HEAD"], worktreeDir, env);
      assert.deepEqual(
        committedFiles.split(/\r?\n/).filter(Boolean),
        ["src/keep.txt"],
        "commit contains exactly the in-cone edit",
      );

      const cleanStatus = await runTrustedGitText(["status", "--porcelain"], worktreeDir, env);
      assert.equal(cleanStatus, "", "sparse worktree is clean after committing the in-cone edit");
    } finally {
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });
});
