import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { resetLocalConfigCache } from "../../src/git/configCache.js";
import { TestRepo } from "./harness.js";

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

function getLocalConfigValue(repo: TestRepo, key: string): string {
  const out = repo.runGit(["config", "--get", key]);
  assert.equal(out.status, 0, out.stderr || out.stdout);
  return out.stdout.trim();
}

describe("sd hooks status workflow", () => {
  it("reports managed hooks as integrated after init", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "initial"]] });
    try {
      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const status = await repo.runSd(["hooks", "status"]);
      assert.equal(status.status, 0, combineOutput(status));
      assert.match(combineOutput(status), /integrated/i);
      assert.match(combineOutput(status), /protected/i);
    } finally {
      repo.destroy();
    }
  });

  it("reports hooks-path contention on status without mutating core.hooksPath", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "initial"]] });
    try {
      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const stolenHooksDir = repo.abs(".husky");
      assert.equal(repo.runGit(["config", "core.hooksPath", stolenHooksDir]).status, 0);
      resetLocalConfigCache();

      const status = await repo.runSd(["hooks", "status"]);
      assert.equal(status.status, 0, combineOutput(status));
      assert.match(combineOutput(status), /hooks-path-contention/);
      assert.equal(getLocalConfigValue(repo, "core.hooksPath"), stolenHooksDir);
    } finally {
      resetLocalConfigCache();
      repo.destroy();
    }
  });
});
