import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

const skipAll = process.env.SODA_TEST_PAL !== "production";

describe("repo bootstrap production smoke", { skip: skipAll }, () => {
  it("refreshes the real git index for submitted paths that had unrelated staged content", async () => {
    const root = mkTempDir("soda-submit-index-refresh-");
    const home = mkTempDir("soda-bootstrap-home-");
    const env = makeEnv(home);
    const repoDir = path.join(root, "repo");
    fs.mkdirSync(repoDir, { recursive: true });

    try {
      assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "repo init");
      assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0);
      assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0);
      fs.writeFileSync(path.join(repoDir, "tracked.txt"), "base\n");
      assert.equal((await runGit(["add", "tracked.txt"], repoDir, env)).status, 0);
      assert.equal((await runGit(["commit", "-m", "base"], repoDir, env)).status, 0, "base commit");

      fs.writeFileSync(path.join(repoDir, "tracked.txt"), "staged\n");
      assert.equal((await runGit(["add", "tracked.txt"], repoDir, env)).status, 0, "stage unrelated content");
      fs.writeFileSync(path.join(repoDir, "tracked.txt"), "submitted\n");

      const submit = await runSd(["submit", "-d", "submit worktree content"], repoDir, env);
      assert.equal(submit.status, 0, `sd submit failed: ${submit.stderr || submit.stdout}`);
      assert.equal((await runGit(["show", "HEAD:tracked.txt"], repoDir, env)).stdout, "submitted\n");
      assert.equal((await runGit(["diff", "--cached", "--", "tracked.txt"], repoDir, env)).stdout, "");
      assert.equal((await runGit(["diff", "--", "tracked.txt"], repoDir, env)).stdout, "");
      assert.equal((await runGit(["status", "--short", "--", "tracked.txt"], repoDir, env)).stdout, "");
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});
