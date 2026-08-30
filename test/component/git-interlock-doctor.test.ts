import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { resetLocalConfigCache } from "../../src/git/configCache.js";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

function doctorData(stdout: string): Array<{ name?: string; ok?: boolean; detail?: string; hint?: string; action?: string; issueKind?: string }> {
  return (/* SAFETY: asserted as { data: Array<{ name?: string; ok?: boolean; detail?: string; hint?: string; action?: string; issueKind?: string }> }. */ JSON.parse(stdout) as { data: Array<{ name?: string; ok?: boolean; detail?: string; hint?: string; action?: string; issueKind?: string }> }).data;
}

function findInterlock(records: Array<{ name?: string; ok?: boolean; detail?: string; hint?: string; action?: string; issueKind?: string }>) {
  const record = records.find((entry) => entry.name === "git-interlock");
  assert.ok(record, "doctor output should include git-interlock");
  return record;
}

async function initRepo(repo: TestRepo): Promise<void> {
  repo.writeFile("README.md", "base\n");
  assert.equal(repo.runGit(["config", "--local", "user.name", "Test User"]).status, 0);
  assert.equal(repo.runGit(["config", "--local", "user.email", "test@example.com"]).status, 0);
  assert.equal(repo.runGit(["add", "README.md"]).status, 0, "the initial file should be staged");
  assert.equal(repo.runGit(["commit", "-m", "initial"]).status, 0, "the initial commit should succeed");
}

describe("git interlock doctor", () => {
  it("reports missing managed hooks and repairs them", async () => {
    const repo = new TestRepo();
    try {
      await initRepo(repo);
      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const hooksPath = repo.runGit(["config", "--get", "core.hooksPath"]).stdout.trim();
      assert.ok(hooksPath, "sd init should configure core.hooksPath");
      const managedHooksDir = path.join(repo.workspaceRepoDir(), "git-hooks");
      fs.rmSync(path.join(managedHooksDir, "reference-transaction"), { force: true });

      const unhealthy = await repo.runSd(["doctor"]);
      assert.equal(unhealthy.status, 1, `doctor should fail when a managed hook is missing: ${combineOutput(unhealthy)}`);
      const unhealthyRecord = findInterlock(doctorData(unhealthy.stdout));
      assert.equal(unhealthyRecord.ok, false);
      assert.match(unhealthyRecord.action ?? unhealthyRecord.hint ?? "", /sd doctor fix/);

      const repaired = await repo.runSd(["doctor", "fix"]);
      assert.equal(repaired.status, 0, `doctor fix should repair the missing managed hook: ${combineOutput(repaired)}`);
      assert.equal(fs.existsSync(path.join(managedHooksDir, "reference-transaction")), true);
    } finally {
      repo.destroy();
    }
  });

  it("adopts a user-owned core.hooksPath during sd init so doctor stays healthy", async () => {
    const repo = new TestRepo();
    try {
      await initRepo(repo);
      const customHooksDir = repo.abs("custom-hooks");
      fs.mkdirSync(customHooksDir, { recursive: true });
      assert.equal(repo.runGit(["config", "core.hooksPath", customHooksDir]).status, 0, "the custom hooks path should be configured");

      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const managedHooksDir = path.join(repo.workspaceRepoDir(), "git-hooks").replace(/\\/g, "/");
      assert.equal(repo.runGit(["config", "--get", "core.hooksPath"]).stdout.trim().replace(/\\/g, "/"), managedHooksDir);

      const healthy = await repo.runSd(["doctor"]);
      assert.equal(healthy.status, 0, `doctor should pass after init adopts the prior hooks path: ${combineOutput(healthy)}`);
    } finally {
      repo.destroy();
    }
  });

  it("reports stolen hooksPath contention and names auto-reconcile as the fix", async () => {
    const repo = new TestRepo();
    try {
      await initRepo(repo);
      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const stolenHooksDir = repo.abs(".husky");
      assert.equal(repo.runGit(["config", "core.hooksPath", stolenHooksDir]).status, 0);
      resetLocalConfigCache();

      const unhealthy = await repo.runSd(["doctor"]);
      assert.equal(unhealthy.status, 1, `doctor should fail when hooksPath is stolen: ${combineOutput(unhealthy)}`);
      const record = findInterlock(doctorData(unhealthy.stdout));
      assert.equal(record.ok, false);
      assert.equal(record.issueKind, "user-owned-hooks-path");
      const remediation = [record.detail, record.hint, record.action].filter((entry): entry is string => Boolean(entry)).join(" ");
      assert.match(remediation, /next sd command/);
    } finally {
      resetLocalConfigCache();
      repo.destroy();
    }
  });
});
