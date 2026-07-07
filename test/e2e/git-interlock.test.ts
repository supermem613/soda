import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { inspectGitInterlock } from "../../src/git/interlock.js";
import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

describe("git interlock memory coverage", () => {
  it("installs managed hooks for raw git commit and push interlock", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "initial"]] });
    try {
      const init = await repo.runSd(["init"]);
      assert.equal(init.status, 0, combineOutput(init));

      const inspection = inspectGitInterlock(repo.cwd);
      assert.equal(inspection.healthy, true, "sd init should install a healthy interlock");
      assert.equal(
        path.normalize(inspection.configuredHooksPath ?? ""),
        path.normalize(inspection.hooksDir),
        "core.hooksPath should target the managed hooks dir",
      );

      const preCommitHook = path.join(inspection.hooksDir, "pre-commit");
      const prePushHook = path.join(inspection.hooksDir, "pre-push");
      assert.ok(fs.existsSync(preCommitHook), "pre-commit hook should be installed");
      assert.ok(fs.existsSync(prePushHook), "pre-push hook should be installed");

      const preCommitBody = fs.readFileSync(preCommitHook, "utf8");
      const prePushBody = fs.readFileSync(prePushHook, "utf8");
      assert.match(preCommitBody, /raw git commit blocked/i);
      assert.match(preCommitBody, /sd submit/i);
      assert.match(prePushBody, /raw git push blocked/i);
      assert.match(prePushBody, /sd push/i);
    } finally {
      repo.destroy();
    }
  });
});
