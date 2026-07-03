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
  describe("git interlock production interop", () => {
    it("blocks raw git commit after sd bootstraps a repo", async () => {
      const root = mkTempDir("soda-git-commit-block-");
      const home = mkTempDir("soda-git-commit-home-");
      const env = makeEnv(home);
      const repoDir = path.join(root, "repo");
      fs.mkdirSync(repoDir, { recursive: true });

      try {
        await initRepoWithBaseline(env, repoDir);
        assert.equal((await runSd(["status"], repoDir, env)).status, 0, "sd status bootstrap");

        fs.writeFileSync(path.join(repoDir, "tracked.txt"), "changed\n");
        assert.equal((await runGit(["add", "tracked.txt"], repoDir, env)).status, 0, "git add tracked.txt");

        const commit = await runGit(["commit", "-m", "raw commit"], repoDir, env);
        assert.notEqual(commit.status, 0, `expected raw git commit to be blocked, got: ${combineOutput(commit)}`);
        const output = combineOutput(commit);
        assert.match(output, /raw git commit blocked/i);
        assert.match(output, /sd submit/i);
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });

    it("blocks raw git push after sd bootstraps a repo", async () => {
      const root = mkTempDir("soda-git-push-block-");
      const home = mkTempDir("soda-git-push-home-");
      const env = makeEnv(home);
      const repoDir = path.join(root, "repo");
      const remoteDir = path.join(root, "remote.git");
      fs.mkdirSync(repoDir, { recursive: true });

      try {
        assert.equal((await runGit(["init", "--bare", remoteDir], root, env)).status, 0, "remote init");
        await initRepoWithBaseline(env, repoDir);
        assert.equal((await runGit(["remote", "add", "origin", remoteDir], repoDir, env)).status, 0, "remote add");
        assert.equal((await runSd(["status"], repoDir, env)).status, 0, "sd status bootstrap");

        const push = await runGit(["push", "origin", "main"], repoDir, env);
        assert.notEqual(push.status, 0, `expected raw git push to be blocked, got: ${combineOutput(push)}`);
        const output = combineOutput(push);
        assert.match(output, /raw git push blocked/i);
        assert.match(output, /sd push/i);
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });
  });
}
