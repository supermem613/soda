// Windows-only repo-identity repros. These rely on case-insensitive filesystem
// semantics (a drive-letter case variant is the SAME directory), which only
// holds on win32. Platform scheduling is expressed in test/pal-manifest.json
// (platformExcludes for linux and darwin), not with node:test skip options, per
// the runner convention enforced by test/unit/test-runner.test.ts.
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";
import { ensureRepoIdentity, repoIdentity, sameRepoIdentity } from "../../src/workspace/repoIdentity.js";

if (process.env.SODA_TEST_PAL === "production") {
  describe("repo identity is independent of path spelling (win32)", () => {
    // End-to-end repro of the cloud-only "no such sidequest" failure. The
    // registry matched a repo by raw path string, which false-negatives when the
    // recorded repoRoot form differs from the refresh-time form. On the Windows
    // runner that difference is a drive-letter/casing spelling of the SAME
    // directory. Identity must be independent of the spelling so refresh resolves.
    it("refreshes a sidequest whose recorded repoRoot differs only by path spelling", async () => {
      const root = mkTempDir("soda-sq-ident-");
      const home = mkTempDir("soda-sq-ident-home-");
      const env = makeEnv(home);
      const repoDir = path.join(root, "repo");
      const sqRoot = path.join(root, "sidequests");
      fs.mkdirSync(repoDir, { recursive: true });
      fs.mkdirSync(sqRoot, { recursive: true });

      try {
        assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "git init");
        assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0, "git config user.name");
        assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0, "git config user.email");
        assert.equal((await runGit(["config", "core.autocrlf", "false"], repoDir, env)).status, 0, "git config core.autocrlf");
        fs.writeFileSync(path.join(repoDir, "app.txt"), "base\n");
        assert.equal((await runGit(["add", "app.txt"], repoDir, env)).status, 0, "git add");
        assert.equal((await runGit(["commit", "-m", "c1"], repoDir, env)).status, 0, "git commit");

        assert.equal((await runSd(["init"], repoDir, env)).status, 0, "sd init");

        const start = await runSd(["sidequest", "start", "solo", "--root", sqRoot], repoDir, env);
        assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

        // Record the repoRoot in a different spelling of the SAME directory: the
        // drive letter case toggled. path.resolve preserves that difference, so
        // the old raw-path match false-negatived while identity is unchanged.
        const registryPath = path.join(home, ".sd", "sidequests.json");
        const registry = JSON.parse(fs.readFileSync(registryPath, "utf8")) as {
          sidequests: Record<string, { repoRoot: string; repoIdentity?: string }>;
        };
        const recorded = registry.sidequests.solo.repoRoot;
        const variant = recorded.charAt(0) === recorded.charAt(0).toUpperCase()
          ? recorded.charAt(0).toLowerCase() + recorded.slice(1)
          : recorded.charAt(0).toUpperCase() + recorded.slice(1);
        assert.notEqual(variant, recorded, "the case variant must differ as a string");
        registry.sidequests.solo.repoRoot = variant;
        fs.writeFileSync(registryPath, JSON.stringify(registry, null, 2) + "\n");

        const refresh = await runSd(["sidequest", "refresh", "solo"], repoDir, env);
        assert.equal(
          refresh.status,
          0,
          `refresh must resolve the sidequest by identity, not path spelling. registry entry=${JSON.stringify(registry.sidequests.solo)} refresh=${refresh.stderr || refresh.stdout}`,
        );
        assert.equal(JSON.parse(refresh.stdout).data[0].status, "up-to-date", "refresh targets the sidequest in the same repo");
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });

    it("derives the SAME identity for the same repo reached by a different path spelling", async () => {
      const root = mkTempDir("soda-id-");
      const repoDir = path.join(root, "repo");
      const idHome = mkTempDir("soda-id-home-");
      const env = makeEnv(idHome);
      fs.mkdirSync(repoDir, { recursive: true });
      try {
        assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "git init");
        assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0, "git config user.name");
        assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0, "git config user.email");
        fs.writeFileSync(path.join(repoDir, "app.txt"), "base\n");
        assert.equal((await runGit(["add", "app.txt"], repoDir, env)).status, 0, "git add");
        assert.equal((await runGit(["commit", "-m", "c1"], repoDir, env)).status, 0, "git commit");

        const variant = repoDir.charAt(0) === repoDir.charAt(0).toUpperCase()
          ? repoDir.charAt(0).toLowerCase() + repoDir.slice(1)
          : repoDir.charAt(0).toUpperCase() + repoDir.slice(1);
        assert.notEqual(variant, repoDir, "the case variant must differ as a string");
        // Mint the id once, then read it back via a differently-cased spelling
        // of the same directory: both reach the same .sd/repo-id file.
        const minted = ensureRepoIdentity(repoDir);
        assert.ok(
          sameRepoIdentity(minted, repoIdentity(variant)),
          "identity is independent of the path spelling",
        );
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(idHome, { recursive: true, force: true });
      }
    });
  });
}
