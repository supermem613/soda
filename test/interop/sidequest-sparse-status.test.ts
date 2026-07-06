import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

if (process.env.SODA_TEST_PAL === "production") {
  describe("sd sidequest sparse status interop", () => {
    it("reports clean sparse status without phantom deletions for out-of-cone tracked files", async () => {
      const root = mkTempDir("soda-sq-sparse-status-");
      const home = mkTempDir("soda-sq-sparse-status-home-");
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

        fs.mkdirSync(path.join(repoDir, "src"), { recursive: true });
        fs.mkdirSync(path.join(repoDir, "docs"), { recursive: true });
        fs.writeFileSync(path.join(repoDir, "src", "keep.txt"), "keep\n", "utf8");
        fs.writeFileSync(path.join(repoDir, "docs", "skip.txt"), "skip\n", "utf8");
        assert.equal((await runGit(["add", "."], repoDir, env)).status, 0, "git add");
        assert.equal((await runGit(["commit", "-m", "seed files"], repoDir, env)).status, 0, "git commit");

        assert.equal((await runSd(["init"], repoDir, env)).status, 0, "sd init");

        const start = await runSd(["sidequest", "start", "sparse-status", "--root", sqRoot, "--sparse", "src"], repoDir, env);
        assert.equal(start.status, 0, `sparse sidequest start failed: ${start.stderr || start.stdout}`);
        const started = JSON.parse(start.stdout) as { data: Array<{ path?: string }> };
        const sqPath = started.data[0].path!;

        assert.equal(fs.existsSync(path.join(sqPath, "src", "keep.txt")), true, "requested sparse path is materialized");
        assert.equal(fs.existsSync(path.join(sqPath, "docs", "skip.txt")), false, "unrelated tracked directory remains out of cone");

        const status = await runSd(["status"], sqPath, env);
        assert.equal(status.status, 0, `sd status failed: ${status.stderr || status.stdout}`);
        const parsed = JSON.parse(status.stdout) as {
          data: {
            summary: {
              clean?: boolean;
              deleted?: number;
              conflicts?: number;
            };
            files?: Array<{ path?: string }>;
          };
        };

        assert.equal(parsed.data.summary.clean, true, `expected clean sparse status but got: ${status.stdout}`);
        assert.equal(parsed.data.summary.deleted, 0, `expected no deletions but got: ${status.stdout}`);
        assert.equal(parsed.data.summary.conflicts, 0, `expected no conflicts but got: ${status.stdout}`);
        assert.ok(
          !((parsed.data.files ?? []).some((entry) => entry.path === "docs/skip.txt")),
          `expected no file entry for out-of-cone tracked file but got: ${status.stdout}`,
        );
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });
  });
}
