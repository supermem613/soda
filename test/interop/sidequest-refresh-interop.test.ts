import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

if (process.env.SODA_TEST_PAL === "production") {
  describe("sidequest refresh interop", () => {
    it("refreshes a child sidequest from its immediate originRef", async () => {
      const root = mkTempDir("soda-sq-refresh-");
      const home = mkTempDir("soda-sq-refresh-home-");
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

        const parentStart = await runSd(["sidequest", "start", "parent", "--root", sqRoot], repoDir, env);
        assert.equal(parentStart.status, 0, `parent start failed: ${parentStart.stderr || parentStart.stdout}`);
        const parentSqPath = (JSON.parse(parentStart.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

        fs.writeFileSync(path.join(parentSqPath, "parent.txt"), "parent\n");
        assert.equal((await runSd(["submit", "-d", "parent work"], parentSqPath, env)).status, 0, "submit in parent sidequest");

        const childStart = await runSd(["sidequest", "start", "child", "--root", sqRoot], parentSqPath, env);
        assert.equal(childStart.status, 0, `child start failed: ${childStart.stderr || childStart.stdout}`);
        const childPath = (JSON.parse(childStart.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

        fs.writeFileSync(path.join(childPath, "child.txt"), "child\n");
        const childSubmit = await runSd(["submit", "-d", "child work"], childPath, env);
        assert.equal(childSubmit.status, 0, `submit in child sidequest failed: ${childSubmit.stderr || childSubmit.stdout}`);

        fs.writeFileSync(path.join(parentSqPath, "parent-after.txt"), "parent-after\n");
        assert.equal((await runSd(["submit", "-d", "parent advance"], parentSqPath, env)).status, 0, "advance parent sidequest");

        const refresh = await runSd(["sidequest", "refresh", "child"], repoDir, env);
        assert.equal(refresh.status, 0, `child refresh failed: ${refresh.stderr || refresh.stdout}`);
        const refreshed = JSON.parse(refresh.stdout).data[0] as { status?: string };
        assert.equal(refreshed.status, "refreshed", "child refresh reports refreshed");

        const childTip = (await runGit(["rev-parse", "refs/sd/streams/child"], repoDir, env)).stdout.trim();
        const parentTip = (await runGit(["rev-parse", "refs/sd/streams/parent"], repoDir, env)).stdout.trim();
        const parents = (await runGit(["rev-list", "--parents", "-n", "1", childTip], repoDir, env)).stdout.trim().split(/\s+/).slice(1);
        assert.ok(parents.includes(parentTip), "child refresh rebases onto the parent sidequest stream tip");
        assert.equal(fs.readFileSync(path.join(childPath, "parent-after.txt"), "utf8"), "parent-after\n", "child refresh carries the parent-side change");
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });

    // Repro of the cloud-only "no such sidequest" failure: the registry matched
    // a repo by raw path string, which false-negatives when the recorded
    // repoRoot form differs from the refresh-time form. On the Windows runner
    // that difference is a drive-letter/casing spelling of the SAME directory.
    // Identity must be independent of the path spelling, so refresh resolves the
    // sidequest regardless. Case-insensitive filesystems (win32) treat the
    // variant as the same directory, which is the exact runner condition.
    it("refreshes a sidequest whose recorded repoRoot differs only by path spelling", { skip: process.platform !== "win32" }, async () => {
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

        const start = await runSd(["sidequest", "start", "solo", "--root", sqRoot], repoDir, env);
        assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

        // Record the repoRoot in a different spelling of the SAME directory: the
        // drive letter case toggled. path.resolve preserves that difference, so
        // the old raw-path match false-negatived while identity is unchanged.
        const registryPath = path.join(home, ".sd", "sidequests.json");
        const registry = JSON.parse(fs.readFileSync(registryPath, "utf8")) as {
          sidequests: Record<string, { repoRoot: string }>;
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
  });
}
