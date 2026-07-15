import path from "node:path";

import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

function getLocalConfigValue(repo: TestRepo, key: string): string {
  const out = repo.runGit(["config", "--get", key]);
  assert.equal(out.status, 0, out.stderr || out.stdout);
  return out.stdout.trim();
}

describe("sd hooks integrate/status workflow", () => {
  it("reports preview routing, installs managed hooks, reports status, and rolls back", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "initial"]] });
    try {
      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const priorHooksPath = ".user-hooks";
      const config = repo.runGit(["config", "--local", "core.hooksPath", priorHooksPath]);
      assert.equal(config.status, 0, `failed to seed core.hooksPath: ${combineOutput(config)}`);

      const preview = await repo.runSd(["hooks", "integrate", "--preview"]);
      assert.equal(preview.status, 0, combineOutput(preview));
      assert.match(combineOutput(preview), /current/i);
      assert.match(combineOutput(preview), /managed/i);
      assert.equal(getLocalConfigValue(repo, "core.hooksPath"), priorHooksPath);

      const managedHooksDir = path.join(repoWorkspaceDir(repo.cwd), "git-hooks").replace(/\\/g, "/");

      const integrate = await repo.runSd(["hooks", "integrate", "--yes"]);
      assert.equal(integrate.status, 0, combineOutput(integrate));
      assert.equal(getLocalConfigValue(repo, "core.hooksPath"), managedHooksDir);

      const status = await repo.runSd(["hooks", "status"]);
      assert.equal(status.status, 0, combineOutput(status));
      assert.match(combineOutput(status), /integrated/i);
      assert.match(combineOutput(status), /protected/i);

      const rollback = await repo.runSd(["hooks", "integrate", "--rollback"]);
      assert.equal(rollback.status, 0, combineOutput(rollback));
      assert.equal(getLocalConfigValue(repo, "core.hooksPath"), priorHooksPath);
    } finally {
      repo.destroy();
    }
  });
});
