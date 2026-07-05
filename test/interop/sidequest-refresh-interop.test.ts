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

        assert.equal((await runSd(["init"], repoDir, env)).status, 0, "sd init");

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
  });
}
