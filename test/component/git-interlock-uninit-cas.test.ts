import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { resetLocalConfigCache } from "../../src/git/configCache.js";
import { TestRepo } from "./harness.js";

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

function getLocalHooksPath(repo: TestRepo): string {
  const result = repo.runGit(["config", "--local", "--get", "core.hooksPath"]);
  assert.equal(result.status, 0, combineOutput(result));
  return result.stdout.trim();
}

function uninitItems(stdout: string): Array<{ kind?: string; path?: string | null; status?: string; reason?: string }> {
  return (/* SAFETY: asserted as { data: { items: Array<{ kind?: string; path?: string | null; status?: string; reason?: string }> } }. */ JSON.parse(stdout) as { data: { items: Array<{ kind?: string; path?: string | null; status?: string; reason?: string }> } }).data.items;
}

describe("git interlock uninit CAS restore", () => {
  it("restores the captured prior hooks path when uninit targets the managed hooks generation", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "initial"]] });
    try {
      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const priorHooksPath = ".user-hooks";
      assert.equal(repo.runGit(["config", "--local", "core.hooksPath", priorHooksPath]).status, 0);
      resetLocalConfigCache();

      const opened = await repo.runSd(["opened"]);
      assert.equal(opened.status, 0, combineOutput(opened));

      const uninit = await repo.runSd(["uninit"]);
      assert.equal(uninit.status, 0, combineOutput(uninit));
      assert.equal(getLocalHooksPath(repo), priorHooksPath);
    } finally {
      resetLocalConfigCache();
      repo.destroy();
    }
  });

  it("retains a diverged hooks path when uninit sees a changed core.hooksPath", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "initial"]] });
    try {
      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const priorHooksPath = ".user-hooks";
      const divergedHooksPath = ".diverged-hooks";
      assert.equal(repo.runGit(["config", "--local", "core.hooksPath", priorHooksPath]).status, 0);
      resetLocalConfigCache();

      const opened = await repo.runSd(["opened"]);
      assert.equal(opened.status, 0, combineOutput(opened));
      assert.equal(repo.runGit(["config", "--local", "core.hooksPath", divergedHooksPath]).status, 0);
      resetLocalConfigCache();

      const uninit = await repo.runSd(["uninit"]);
      assert.equal(uninit.status, 0, combineOutput(uninit));
      assert.equal(getLocalHooksPath(repo), divergedHooksPath);
      const hooksItem = uninitItems(uninit.stdout).find((item) => item.kind === "core.hooksPath");
      assert.equal(hooksItem?.status, "retained");
      assert.match(hooksItem?.reason ?? "", /diverged/i);
    } finally {
      resetLocalConfigCache();
      repo.destroy();
    }
  });

  it("restores an auto-adopted prior hooks path on uninit", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "initial"]] });
    try {
      const priorHooksPath = ".user-hooks";
      assert.equal(repo.runGit(["config", "--local", "core.hooksPath", priorHooksPath]).status, 0);

      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const uninit = await repo.runSd(["uninit"]);
      assert.equal(uninit.status, 0, combineOutput(uninit));
      assert.equal(getLocalHooksPath(repo), priorHooksPath);
    } finally {
      repo.destroy();
    }
  });

  it("retains a stolen hooks path when uninit runs before auto-reconcile", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "initial"]] });
    try {
      const priorHooksPath = ".user-hooks";
      assert.equal(repo.runGit(["config", "--local", "core.hooksPath", priorHooksPath]).status, 0);

      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));
      assert.equal(repo.runGit(["config", "--local", "core.hooksPath", ".husky"]).status, 0);
      resetLocalConfigCache();

      const uninit = await repo.runSd(["uninit"]);
      assert.equal(uninit.status, 0, combineOutput(uninit));
      assert.equal(getLocalHooksPath(repo), ".husky");
      const hooksItem = uninitItems(uninit.stdout).find((item) => item.kind === "core.hooksPath");
      assert.equal(hooksItem?.status, "retained");
      assert.match(hooksItem?.reason ?? "", /diverged/i);
    } finally {
      resetLocalConfigCache();
      repo.destroy();
    }
  });
});
