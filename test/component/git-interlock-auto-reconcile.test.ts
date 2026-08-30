import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { resetLocalConfigCache } from "../../src/git/configCache.js";
import { readInterlockMeta } from "../../src/git/interlockMeta.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

describe("git interlock auto-reconcile", () => {
  it("re-points a stolen core.hooksPath on the next sd command", async () => {
    const repo = new TestRepo();
    try {
      repo.writeFile("README.md", "base\n");
      assert.equal(repo.runGit(["add", "README.md"]).status, 0);
      assert.equal(repo.runGit(["commit", "-m", "initial"]).status, 0);
      const priorHooksPath = ".user-hooks";
      assert.equal(repo.runGit(["config", "--local", "core.hooksPath", priorHooksPath]).status, 0);

      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, `${init.stdout}\n${init.stderr}`);

      const managedHooksDir = path.join(repo.workspaceRepoDir(), "git-hooks").replace(/\\/g, "/");
      const stolenHooksDir = repo.abs(".husky");
      assert.equal(repo.runGit(["config", "core.hooksPath", stolenHooksDir]).status, 0);
      resetLocalConfigCache();

      const opened = await repo.runSd(["opened"]);
      assert.equal(opened.status, 0, `${opened.stdout}\n${opened.stderr}`);
      assert.equal(
        repo.runGit(["config", "--get", "core.hooksPath"]).stdout.trim().replace(/\\/g, "/"),
        managedHooksDir,
        "the next sd command must restore soda dispatchers after a stolen hooksPath",
      );
      const recordedMeta = readInterlockMeta(repoWorkspaceDir(repo.cwd));
      assert.equal(recordedMeta?.priorHooksPath, priorHooksPath);
    } finally {
      resetLocalConfigCache();
      repo.destroy();
    }
  });
});
