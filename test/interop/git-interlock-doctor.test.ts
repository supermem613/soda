import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

interface DoctorRecord {
  name?: string;
  ok?: boolean;
  detail?: string;
  hint?: string;
  action?: string;
  issueKind?: string;
}

function parseData(result: { stdout: string }): DoctorRecord[] {
  return JSON.parse(result.stdout).data as DoctorRecord[];
}

function findInterlock(records: DoctorRecord[]): DoctorRecord {
  const record = records.find((entry) => entry.name === "git-interlock");
  assert.ok(record, "doctor output should include git-interlock");
  return record;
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
  describe("git interlock doctor production interop", () => {
    it("reports missing managed hooks and repairs them", async () => {
      const root = mkTempDir("soda-git-interlock-doctor-");
      const home = mkTempDir("soda-git-interlock-doctor-home-");
      const env = makeEnv(home);
      const repoDir = path.join(root, "repo");
      fs.mkdirSync(repoDir, { recursive: true });

      try {
        await initRepo(env, repoDir);
        assert.equal((await runSd(["status"], repoDir, env)).status, 0, "sd status bootstrap");
        const hooksPath = (await runGit(["config", "--get", "core.hooksPath"], repoDir, env)).stdout.trim();
        assert.ok(hooksPath, "sd bootstrap should configure core.hooksPath");
        fs.rmSync(path.join(hooksPath, "reference-transaction"), { force: true });

        const unhealthy = await runSd(["doctor"], repoDir, env);
        assert.equal(unhealthy.status, 1, "doctor should fail when a managed hook is missing");
        const unhealthyRecord = findInterlock(parseData(unhealthy));
        assert.equal(unhealthyRecord.ok, false);
        assert.match(unhealthyRecord.action ?? unhealthyRecord.hint ?? "", /sd doctor --fix/);

        const repaired = await runSd(["doctor", "--fix"], repoDir, env);
        assert.equal(repaired.status, 0, `doctor --fix failed: ${repaired.stderr || repaired.stdout}`);
        assert.equal(fs.existsSync(path.join(hooksPath, "reference-transaction")), true);

        const commit = await runGit(["commit", "--allow-empty", "-m", "raw"], repoDir, env);
        assert.notEqual(commit.status, 0, "raw git commit should be blocked after repair");
        assert.match(`${commit.stdout}\n${commit.stderr}`, /blocked/);
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });

    it("reports and preserves a user-owned core.hooksPath", async () => {
      const root = mkTempDir("soda-git-interlock-user-hooks-");
      const home = mkTempDir("soda-git-interlock-user-hooks-home-");
      const env = makeEnv(home);
      const repoDir = path.join(root, "repo");
      const customHooksDir = path.join(repoDir, "custom-hooks");
      fs.mkdirSync(repoDir, { recursive: true });

      try {
        await initRepo(env, repoDir);
        fs.mkdirSync(customHooksDir, { recursive: true });
        assert.equal((await runGit(["config", "core.hooksPath", customHooksDir], repoDir, env)).status, 0);
        assert.equal((await runSd(["status"], repoDir, env)).status, 0, "sd status bootstrap");

        const unhealthy = await runSd(["doctor"], repoDir, env);
        assert.equal(unhealthy.status, 1, "doctor should fail when hooksPath is user-owned");
        const unhealthyRecord = findInterlock(parseData(unhealthy));
        assert.equal(unhealthyRecord.ok, false);
        assert.equal(unhealthyRecord.issueKind, "user-owned-hooks-path");

        const fixed = await runSd(["doctor", "--fix"], repoDir, env);
        assert.equal(fixed.status, 1, "doctor --fix should not overwrite user-owned hooksPath");
        const configured = (await runGit(["config", "--get", "core.hooksPath"], repoDir, env)).stdout.trim();
        assert.equal(configured, customHooksDir);
        assert.equal(fs.existsSync(path.join(customHooksDir, "reference-transaction")), false);
      } finally {
        fs.rmSync(root, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });
  });
}
