import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  hiddenBrowserWindowSpawnOptions,
  hiddenSpawnSyncOptions,
  runGitRawAsync,
  runSetup,
} from "../../src/platform/proc.js";
import { installRunnerGitBackend, testGitBackend } from "../support/testBackend.js";

describe("platform process seam", () => {
  it("hides synchronous subprocess launches on Windows", () => {
    const options = hiddenSpawnSyncOptions({ cwd: "repo" });

    assert.equal(options.windowsHide, true);
    assert.equal(options.cwd, "repo");
  });

  it("hides vdiff browser-window launcher processes on Windows", () => {
    const options = hiddenBrowserWindowSpawnOptions();

    assert.equal(options.windowsHide, true);
    assert.equal(options.stdio, "ignore");
  });

  it("routes async git calls through the runner-installed async backend", async () => {
    installRunnerGitBackend("memory");
    testGitBackend.drainCalls();
    const repoRoot = mkdtempSync(join(tmpdir(), "soda-async-git-"));

    try {
      const result = await runGitRawAsync(["init"], { cwd: repoRoot });

      assert.equal(result.status, 0);
      assert.deepEqual(testGitBackend.drainCalls(), [["init"]]);
    } finally {
      rmSync(repoRoot, { recursive: true, force: true });
    }
  });

  it("routes package-manager setup through the runner-installed backend", () => {
    installRunnerGitBackend("memory");

    const result = runSetup("npm", ["ci"], "/x");

    assert.deepEqual(result, { status: 0, stdout: "", stderr: "" });
  });

});
