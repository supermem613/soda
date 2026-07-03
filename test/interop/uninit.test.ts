import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

type ProcessResult = {
  status: number;
  stdout: string;
  stderr: string;
};

function combineOutput(result: ProcessResult): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

async function initRepoWithBaseline(env: NodeJS.ProcessEnv, repoDir: string): Promise<void> {
  assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "repo init");
  assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0);
  assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0);
  fs.writeFileSync(path.join(repoDir, "README.md"), "base\n");
  assert.equal((await runGit(["add", "README.md"], repoDir, env)).status, 0);
  assert.equal((await runGit(["commit", "-m", "initial"], repoDir, env)).status, 0, "initial commit");
}

if (process.env.SODA_TEST_PAL === "production") {
  describe("uninit production interop", () => {
    it("removes the soda interlock so raw git commits work again", async () => {
      const root = mkTempDir("soda-uninit-" );
      const home = mkTempDir("soda-uninit-home-" );
      const env = makeEnv(home);
      const repoDir = path.join(root, "repo");
      fs.mkdirSync(repoDir, { recursive: true });

      try {
        await initRepoWithBaseline(env, repoDir);
        assert.equal((await runSd(["status"], repoDir, env)).status, 0, "sd status bootstrap");

        fs.writeFileSync(path.join(repoDir, "tracked.txt"), "changed\n");
        assert.equal((await runGit(["add", "tracked.txt"], repoDir, env)).status, 0, "git add tracked.txt");

        const blocked = await runGit(["commit", "-m", "raw commit"], repoDir, env);
        assert.notEqual(blocked.status, 0, `expected raw git commit to be blocked, got: ${combineOutput(blocked)}`);
        assert.match(combineOutput(blocked), /raw git commit blocked/i);

        const uninitResult = await runSd(["uninit"], repoDir, env);
        assert.equal(uninitResult.status, 0, `sd uninit should succeed: ${combineOutput(uninitResult)}`);
        const payload = JSON.parse(uninitResult.stdout);
        assert.equal(payload.command, "uninit");
        assert.equal(payload.ok, true);
        assert.ok(payload.data.items.some((item: { kind: string; status: string }) => item.kind === "workspace" && item.status === "removed"));

        const workspaceDir = path.join(repoDir, ".sd");
        assert.equal(fs.existsSync(workspaceDir), false, "repo .sd workspace should be removed");

        const hooksConfig = await runGit(["config", "--get", "core.hooksPath"], repoDir, env);
        assert.notEqual(hooksConfig.status, 0, "core.hooksPath should be unset after uninit");

        const commit = await runGit(["commit", "-m", "raw commit after uninit"], repoDir, env);
        assert.equal(commit.status, 0, `expected raw git commit to succeed after uninit: ${combineOutput(commit)}`);
        const output = combineOutput(commit);
        assert.doesNotMatch(output, /raw git commit blocked/i);
        assert.doesNotMatch(output, /soda:/i);
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });
  });
}
