import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

async function initRepo(env: NodeJS.ProcessEnv, repoDir: string): Promise<void> {
  assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "git init");
  assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0);
  assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0);
  fs.writeFileSync(path.join(repoDir, "README.md"), "base\n");
  assert.equal((await runGit(["add", "README.md"], repoDir, env)).status, 0);
  assert.equal((await runGit(["commit", "-m", "initial"], repoDir, env)).status, 0, "initial commit");
}

if (process.env.SODA_TEST_PAL === "production") {
  describe("git interlock developer bypass production interop", () => {
    it("disables, reports, and re-enables raw git commit blocking via sd dev", async () => {
      const root = mkTempDir("soda-git-interlock-dev-");
      const home = mkTempDir("soda-git-interlock-dev-home-");
      const env = makeEnv(home);
      const repoDir = path.join(root, "repo");
      fs.mkdirSync(repoDir, { recursive: true });

      try {
        await initRepo(env, repoDir);
        assert.equal((await runSd(["status"], repoDir, env)).status, 0, "sd status bootstrap");

        fs.writeFileSync(path.join(repoDir, "tracked.txt"), "changed\n");
        assert.equal((await runGit(["add", "tracked.txt"], repoDir, env)).status, 0, "git add tracked.txt");

        const disable = await runSd(["dev", "git-interlock", "disable", "--reason", "interop"], repoDir, env);
        assert.equal(disable.status, 0, `dev disable failed: ${combineOutput(disable)}`);
        assert.match(combineOutput(disable), /disabled/i);

        const commit = await runGit(["commit", "-m", "dev bypass"], repoDir, env);
        assert.equal(commit.status, 0, `expected raw git commit to succeed when disabled: ${combineOutput(commit)}`);

        const doctor = await runSd(["doctor"], repoDir, env);
        assert.equal(doctor.status, 1, `doctor should report unhealthy when developer-disabled: ${combineOutput(doctor)}`);
        const doctorData = JSON.parse(doctor.stdout).data as Array<{ name?: string; ok?: boolean; detail?: string; hint?: string; issueKind?: string }>;
        const interlockRecord = doctorData.find((entry) => entry.name === "git-interlock");
        assert.ok(interlockRecord, "doctor output should include git-interlock");
        assert.equal(interlockRecord.ok, false);
        assert.match(interlockRecord.detail ?? "", /developer/i);
        assert.match(interlockRecord.hint ?? "", /sd dev git-interlock enable/i);

        const status = await runSd(["dev", "git-interlock", "status"], repoDir, env);
        assert.equal(status.status, 0, `dev status failed: ${combineOutput(status)}`);
        assert.match(combineOutput(status), /disabled/i);
        assert.match(combineOutput(status), /interop/i);

        const enable = await runSd(["dev", "git-interlock", "enable"], repoDir, env);
        assert.equal(enable.status, 0, `dev enable failed: ${combineOutput(enable)}`);
        assert.match(combineOutput(enable), /enabled/i);

        const blocked = await runGit(["commit", "--allow-empty", "-m", "blocked after enable"], repoDir, env);
        assert.notEqual(blocked.status, 0, `expected raw git commit to be blocked after enable: ${combineOutput(blocked)}`);
        assert.match(combineOutput(blocked), /blocked/i);
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });
  });
}
