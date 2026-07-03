// Direct coverage for the canonical repo-identity primitive against REAL git.
// The primitive derives identity from the root-commit SHA, so it must be the
// same for a repo regardless of the path SPELLING used to reach it, different
// for genuinely different repos, and unaffected by a failing realpath (the
// primary branch never touches realpath). Memory PAL cannot exercise this
// because its backend keys repos by a case-sensitive resolved path, so this
// lives with the production interop suite.
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit } from "./support/real-interop.js";
import { repoIdentity, sameRepoIdentity } from "../../src/workspace/repoIdentity.js";
import { setHostFs } from "../../src/platform/hostFs.js";

async function initRepoWithCommit(dir: string, seed: string): Promise<void> {
  const env = makeEnv(mkTempDir("soda-id-home-"));
  assert.equal((await runGit(["init", "-b", "main"], dir, env)).status, 0, "git init");
  assert.equal((await runGit(["config", "user.name", "Test User"], dir, env)).status, 0, "git config user.name");
  assert.equal((await runGit(["config", "user.email", "test@example.com"], dir, env)).status, 0, "git config user.email");
  fs.writeFileSync(path.join(dir, "app.txt"), seed);
  assert.equal((await runGit(["add", "app.txt"], dir, env)).status, 0, "git add");
  assert.equal((await runGit(["commit", "-m", "c1"], dir, env)).status, 0, "git commit");
}

if (process.env.SODA_TEST_PAL === "production") {
  describe("repo identity primitive", () => {
    it("derives a stable commit-based identity for a repo with a commit", async () => {
      const root = mkTempDir("soda-id-");
      const repoDir = path.join(root, "repo");
      fs.mkdirSync(repoDir, { recursive: true });
      try {
        await initRepoWithCommit(repoDir, "base\n");
        const id = repoIdentity(repoDir);
        assert.match(String(id), /^commit:[0-9a-f]{7,}$/, "identity is the root-commit SHA form");
        assert.ok(sameRepoIdentity(id, repoIdentity(repoDir)), "identity is stable across calls");
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
      }
    });

    it("gives the SAME identity for the same repo reached by a different path spelling", { skip: process.platform !== "win32" }, async () => {
      const root = mkTempDir("soda-id-");
      const repoDir = path.join(root, "repo");
      fs.mkdirSync(repoDir, { recursive: true });
      try {
        await initRepoWithCommit(repoDir, "base\n");
        // Same directory, drive-letter case toggled. On win32 this is the same
        // repo; path.resolve preserves the difference so a raw path compare
        // would false-negative, but identity is the root-commit SHA either way.
        const variant = repoDir.charAt(0) === repoDir.charAt(0).toUpperCase()
          ? repoDir.charAt(0).toLowerCase() + repoDir.slice(1)
          : repoDir.charAt(0).toUpperCase() + repoDir.slice(1);
        assert.notEqual(variant, repoDir, "the case variant must differ as a string");
        assert.ok(
          sameRepoIdentity(repoIdentity(repoDir), repoIdentity(variant)),
          "identity is independent of the path spelling",
        );
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
      }
    });

    it("gives DIFFERENT identities for two independent repos", async () => {
      const rootA = mkTempDir("soda-id-a-");
      const rootB = mkTempDir("soda-id-b-");
      const repoA = path.join(rootA, "repo");
      const repoB = path.join(rootB, "repo");
      fs.mkdirSync(repoA, { recursive: true });
      fs.mkdirSync(repoB, { recursive: true });
      try {
        await initRepoWithCommit(repoA, "a\n");
        await initRepoWithCommit(repoB, "b\n");
        assert.ok(
          !sameRepoIdentity(repoIdentity(repoA), repoIdentity(repoB)),
          "different root commits yield different identities",
        );
      } finally {
        fs.rmSync(rootA, { recursive: true, force: true });
        fs.rmSync(rootB, { recursive: true, force: true });
      }
    });

    it("keeps a stable identity even when realpath canonicalization fails", async () => {
      const root = mkTempDir("soda-id-");
      const repoDir = path.join(root, "repo");
      fs.mkdirSync(repoDir, { recursive: true });
      try {
        await initRepoWithCommit(repoDir, "base\n");
        const expected = repoIdentity(repoDir);
        // The root-commit branch must not depend on realpath. Inject a backend
        // whose realpathSync throws and confirm identity is unchanged.
        const throwingRealpath = new Proxy(fs, {
          get(target, prop) {
            if (prop === "realpathSync") {
              const fn = (): never => {
                throw new Error("realpath unavailable");
              };
              return fn;
            }
            return Reflect.get(target as object, prop);
          },
        }) as typeof fs;
        setHostFs(throwingRealpath);
        try {
          assert.ok(
            sameRepoIdentity(repoIdentity(repoDir), expected),
            "identity from the root commit is unaffected by a failing realpath",
          );
        } finally {
          setHostFs(null);
        }
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
      }
    });
  });
}
