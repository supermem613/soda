// Sidequest batch finish + auto-refresh — the real-git executable spec for
// Phase 4. `sd sidequest finish --owner <id>` folds every owned sidequest in one
// invocation. Two sidequests forked from the same origin tip are co-based:
// finishing the first advances origin, so the batch must refresh the second onto
// the advanced origin before folding it. Both prune when the refresh is clean.
//
// REAL-filesystem interop test: drives the built sd binary against real git
// worktrees. It deliberately does NOT import the e2e harness (which forces the
// in-memory PAL); the point is to validate the real-git primitives the batch uses.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "../../interop/support/real-interop.js";

interface Fixture {
  root: string;
  home: string;
  repoDir: string;
  sqRoot: string;
  env: NodeJS.ProcessEnv;
}

async function setupRepo(): Promise<Fixture> {
  const root = mkTempDir("soda-sq-batch-");
  const home = mkTempDir("soda-sq-batch-home-");
  const env = makeEnv(home);
  const repoDir = path.join(root, "repo");
  const sqRoot = path.join(root, "sidequests");
  fs.mkdirSync(repoDir, { recursive: true });

  assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "git init");
  assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0, "git config name");
  assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0, "git config email");
  assert.equal((await runGit(["config", "core.autocrlf", "false"], repoDir, env)).status, 0, "git config autocrlf");
  fs.writeFileSync(path.join(repoDir, "app.txt"), "v1\n");
  assert.equal((await runGit(["add", "app.txt"], repoDir, env)).status, 0, "git add");
  assert.equal((await runGit(["commit", "-m", "c1"], repoDir, env)).status, 0, "git commit");

  assert.equal((await runSd(["init"], repoDir, env)).status, 0, "sd init");

  return { root, home, repoDir, sqRoot, env };
}

function cleanup(fx: Fixture): void {
  fs.rmSync(fx.root, { recursive: true, force: true });
  fs.rmSync(fx.home, { recursive: true, force: true });
}

describe("sd sidequest — batch finish with auto-refresh of co-based entries (real git)", () => {
  it("finishes both owned sidequests, refreshing the co-based one before folding", async () => {
    const fx = await setupRepo();
    const { repoDir, sqRoot, env } = fx;
    try {
      const start1 = await runSd(["sidequest", "start", "feat1", "--owner", "alice", "--root", sqRoot], repoDir, env);
      assert.equal(start1.status, 0, `start feat1 failed: ${start1.stderr || start1.stdout}`);
      const sq1 = (JSON.parse(start1.stdout) as { data: Array<{ name?: string; path?: string }> }).data.find((d) => d.name === "feat1")!.path!;
      const start2 = await runSd(["sidequest", "start", "feat2", "--owner", "alice", "--root", sqRoot], repoDir, env);
      assert.equal(start2.status, 0, `start feat2 failed: ${start2.stderr || start2.stdout}`);
      const sq2 = (JSON.parse(start2.stdout) as { data: Array<{ name?: string; path?: string }> }).data.find((d) => d.name === "feat2")!.path!;

      // Distinct files so the co-based sidequests fold without conflict.
      fs.writeFileSync(path.join(sq1, "f1.txt"), "one\n");
      assert.equal((await runSd(["submit", "-d", "feat1 work"], sq1, env)).status, 0, "submit feat1");
      fs.writeFileSync(path.join(sq2, "f2.txt"), "two\n");
      assert.equal((await runSd(["submit", "-d", "feat2 work"], sq2, env)).status, 0, "submit feat2");

      const finish = await runSd(["sidequest", "finish", "--owner", "alice"], repoDir, env);
      assert.equal(finish.status, 0, `batch finish failed: ${finish.stderr || finish.stdout}`);
      const receipts = (JSON.parse(finish.stdout) as {
        data: Array<{ status?: string; name?: string; cleanup?: string; receipt?: { mergeCommit?: string } }>;
      }).data;
      assert.equal(receipts.length, 2, "batch finish returns a per-item receipt for each owned sidequest");
      const byName = new Map(receipts.map((rc) => [rc.name, rc]));
      for (const name of ["feat1", "feat2"]) {
        const rc = byName.get(name);
        assert.ok(rc, `${name} has a receipt`);
        assert.equal(rc!.status, "finished", `${name} reports finished`);
        assert.equal(rc!.cleanup, "pruned", `${name} is pruned`);
        assert.ok(
          rc!.receipt && typeof rc!.receipt.mergeCommit === "string" && rc!.receipt.mergeCommit.length > 0,
          `${name} carries a merge-commit receipt`,
        );
      }

      assert.ok(!fs.existsSync(sq1), "feat1 worktree dir removed");
      assert.ok(!fs.existsSync(sq2), "feat2 worktree dir removed");
      for (const stream of ["feat1", "feat2"]) {
        assert.notEqual(
          (await runGit(["rev-parse", "--verify", "--quiet", `refs/sd/streams/${stream}`], repoDir, env)).status,
          0,
          `${stream} stream ref deleted`,
        );
      }
      // Both folds landed on the origin worktree's real checkout.
      assert.equal(fs.readFileSync(path.join(repoDir, "f1.txt"), "utf8"), "one\n", "feat1's file is on disk in origin");
      assert.equal(fs.readFileSync(path.join(repoDir, "f2.txt"), "utf8"), "two\n", "feat2's file is on disk in origin");
    } finally {
      cleanup(fx);
    }
  });
});
