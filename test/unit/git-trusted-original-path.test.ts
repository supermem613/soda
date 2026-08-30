import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { buildGitInterlockProvenanceRecord, writeInterlockMeta } from "../../src/git/interlockMeta.js";
import { realGitRun } from "../../src/platform/proc.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";

describe("trusted git original hooks path", () => {
  it("points trusted git -c core.hooksPath at the recorded original hooks dir", () => {
    const repo = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-trusted-orig-")));
    try {
      nodeFs.mkdirSync(path.join(repo, ".git"), { recursive: true });
      const record = buildGitInterlockProvenanceRecord({
        repoRoot: repo,
        priorHooksPath: ".git/hooks",
        scope: "repo",
        generation: 1,
        capturedAt: new Date().toISOString(),
        currentConfig: "",
      });
      writeInterlockMeta(repoWorkspaceDir(repo), record, "");

      const observed = realGitRun(["config", "--get", "core.hooksPath"], { cwd: repo }).stdout.toString("utf8").trim();
      assert.equal(
        observed.replace(/\\/g, "/"),
        record.resolvedHooksPath.replace(/\\/g, "/"),
        "trusted git -c must point at the recorded original hooks path",
      );
    } finally {
      nodeFs.rmSync(repo, { recursive: true, force: true });
    }
  });
});
