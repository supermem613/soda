import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { inspectGitInterlock } from "../../src/git/interlock.js";
import { TestRepo } from "./harness.js";

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

describe("uninit memory coverage", () => {
  it("removes managed interlock state so raw git commits work again", async () => {
    const repo = new TestRepo();
    try {
      repo.writeFile("README.md", "base\n");
      assert.equal(repo.runGit(["config", "--local", "user.name", "Test User"]).status, 0);
      assert.equal(repo.runGit(["config", "--local", "user.email", "test@example.com"]).status, 0);
      assert.equal(repo.runGit(["add", "README.md"]).status, 0, "the initial file should be staged");
      assert.equal(repo.runGit(["commit", "-qm", "initial"]).status, 0, "the initial commit should succeed");

      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const installed = inspectGitInterlock(repo.cwd);
      assert.equal(installed.healthy, true, "sd init should install a healthy interlock");
      assert.ok(installed.configuredHooksPath, "sd init should configure core.hooksPath");

      const uninit = await repo.runSd(["uninit"]);
      assert.equal(uninit.status, 0, `sd uninit should succeed: ${combineOutput(uninit)}`);
      const payload = /* SAFETY: asserted as { command: string; ok: boolean; data: { items: Array<{ kind: string; status: string }> } }. */ JSON.parse(uninit.stdout) as { command: string; ok: boolean; data: { items: Array<{ kind: string; status: string }> } };
      assert.equal(payload.command, "uninit");
      assert.equal(payload.ok, true);
      assert.ok(payload.data.items.some((item) => item.kind === "workspace" && item.status === "removed"));
      assert.ok(payload.data.items.some((item) => item.kind === "core.hooksPath" && item.status === "removed"));

      assert.equal(repo.exists(".sd"), false, "the repo workspace should be removed");

      const uninstalled = inspectGitInterlock(repo.cwd);
      assert.equal(uninstalled.healthy, false, "uninit should leave the repo without an installed interlock");
      assert.equal(uninstalled.status, "missing-core-hooks-path");
    } finally {
      repo.destroy();
    }
  });
});
