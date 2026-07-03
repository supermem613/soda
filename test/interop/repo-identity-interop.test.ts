// Direct coverage for the canonical repo-identity primitive against REAL git.
// Identity is a durable per-clone id minted into the shared `.sd` workspace, so
// it must be stable for a clone, DISTINCT across separate clones of the same
// history, and STABLE when the repo directory is renamed or moved. Memory PAL
// cannot exercise real clone/move semantics, so this lives with the production
// interop suite.
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit } from "./support/real-interop.js";
import { ensureRepoIdentity, repoIdentity, sameRepoIdentity } from "../../src/workspace/repoIdentity.js";

async function initRepoWithCommit(dir: string, seed: string): Promise<void> {
  const env = makeEnv(mkTempDir("soda-id-home-"));
  fs.mkdirSync(dir, { recursive: true });
  assert.equal((await runGit(["init", "-b", "main"], dir, env)).status, 0, "git init");
  assert.equal((await runGit(["config", "user.name", "Test User"], dir, env)).status, 0, "git config user.name");
  assert.equal((await runGit(["config", "user.email", "test@example.com"], dir, env)).status, 0, "git config user.email");
  fs.writeFileSync(path.join(dir, "app.txt"), seed);
  assert.equal((await runGit(["add", "app.txt"], dir, env)).status, 0, "git add");
  assert.equal((await runGit(["commit", "-m", "c1"], dir, env)).status, 0, "git commit");
}

if (process.env.SODA_TEST_PAL === "production") {
  describe("repo identity primitive", () => {
    it("mints a stable, well-formed id for a clone", async () => {
      const root = mkTempDir("soda-id-");
      const repoDir = path.join(root, "repo");
      try {
        await initRepoWithCommit(repoDir, "base\n");
        const id = ensureRepoIdentity(repoDir);
        assert.match(String(id), /^repo:[0-9a-f-]{36}$/, "identity is a durable uuid");
        assert.ok(sameRepoIdentity(id, ensureRepoIdentity(repoDir)), "identity is stable across calls");
        assert.ok(sameRepoIdentity(id, repoIdentity(repoDir)), "repoIdentity reads the minted id");
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
      }
    });

    it("gives DIFFERENT identities to two clones of the same history", async () => {
      const root = mkTempDir("soda-id-clone-");
      const origin = path.join(root, "origin");
      const cloneA = path.join(root, "a");
      const cloneB = path.join(root, "b");
      const env = makeEnv(mkTempDir("soda-id-clone-home-"));
      try {
        await initRepoWithCommit(origin, "base\n");
        assert.equal((await runGit(["clone", origin, cloneA], root, env)).status, 0, "clone a");
        assert.equal((await runGit(["clone", origin, cloneB], root, env)).status, 0, "clone b");

        const idA = ensureRepoIdentity(cloneA);
        const idB = ensureRepoIdentity(cloneB);
        assert.ok(
          !sameRepoIdentity(idA, idB),
          "two clones of the same history get distinct identities",
        );
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
      }
    });

    it("keeps one identity when the repo directory is renamed or moved", async () => {
      const root = mkTempDir("soda-id-move-");
      const before = path.join(root, "before");
      const after = path.join(root, "after");
      try {
        await initRepoWithCommit(before, "base\n");
        const original = ensureRepoIdentity(before);
        // Rename the whole repo directory. The `.sd` workspace moves with it.
        fs.renameSync(before, after);
        assert.ok(
          sameRepoIdentity(repoIdentity(after), original),
          "identity survives a repo directory rename/move",
        );
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
      }
    });
  });
}
