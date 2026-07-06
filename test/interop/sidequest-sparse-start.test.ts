import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

if (process.env.SODA_TEST_PAL === "production") {
  describe("sd sidequest sparse start interop", () => {
    it("creates a sparse worktree, materializes requested paths, and lists the active sidequest", async () => {
      const root = mkTempDir("soda-sq-sparse-");
      const home = mkTempDir("soda-sq-sparse-home-");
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

        const start = await runSd(["sidequest", "start", "sparse-demo", "--root", sqRoot, "--sparse", "src"], repoDir, env);
        assert.equal(start.status, 0, `sparse sidequest start failed: ${start.stderr || start.stdout}`);
        const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

        assert.equal(fs.existsSync(path.join(sqPath, "src", "keep.txt")), true, "requested sparse path is materialized");
        assert.equal(fs.existsSync(path.join(sqPath, "docs", "skip.txt")), false, "unrelated tracked directory remains out of cone");

        const list = await runSd(["sidequest", "list"], repoDir, env);
        assert.equal(list.status, 0, `sidequest list failed: ${list.stderr || list.stdout}`);
        const entries = (JSON.parse(list.stdout) as { data: Array<{ name?: string; state?: string }> }).data;
        const entry = entries.find((candidate) => candidate.name === "sparse-demo");
        assert.ok(entry, "sparse sidequest is listed");
        assert.equal(entry!.state, "active", "sparse sidequest is listed as active");
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });

    it("rejects invalid sparse paths without creating an active sidequest", async () => {
      const root = mkTempDir("soda-sq-sparse-invalid-");
      const home = mkTempDir("soda-sq-sparse-invalid-home-");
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
        fs.writeFileSync(path.join(repoDir, "src", "keep.txt"), "keep\n", "utf8");
        assert.equal((await runGit(["add", "."], repoDir, env)).status, 0, "git add");
        assert.equal((await runGit(["commit", "-m", "seed files"], repoDir, env)).status, 0, "git commit");

        assert.equal((await runSd(["init"], repoDir, env)).status, 0, "sd init");

        const invalid = await runSd(["sidequest", "start", "invalid-sparse-demo", "--root", sqRoot, "--sparse", "missing"], repoDir, env);
        assert.notEqual(invalid.status, 0, "invalid sparse sidequest start should fail");
        assert.match(invalid.stderr || invalid.stdout, /sparse path/i, "invalid sparse path should be rejected before sidequest creation");

        const list = await runSd(["sidequest", "list"], repoDir, env);
        assert.equal(list.status, 0, `sidequest list failed: ${list.stderr || list.stdout}`);
        const entries = (JSON.parse(list.stdout) as { data: Array<{ name?: string; state?: string }> }).data;
        assert.equal(entries.some((candidate) => candidate.name === "invalid-sparse-demo"), false, "invalid sparse sidequest is not listed");
        assert.equal(fs.existsSync(path.join(sqRoot, "invalid-sparse-demo")), false, "invalid sparse sidequest directory is not created");
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });
  });
}
