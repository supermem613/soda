import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  hiddenBrowserWindowSpawnOptions,
  hiddenSpawnSyncOptions,
  runGitRawAsync,
  runSetup,
} from "../../src/platform/proc.js";
import { installRunnerGitBackend, testGitBackend } from "../support/testBackend.js";

const procSourcePath = fileURLToPath(new URL("../../src/platform/proc.ts", import.meta.url));
const procSource = readFileSync(procSourcePath, "utf8");

describe("platform process seam", () => {
  it("routes synchronous subprocess launches through the hidden spawn option helper", () => {
    const spawnSyncCalls = procSource.match(/spawnSync\(/g)?.length ?? 0;
    const guardedSpawnSyncCalls = procSource.match(/spawnSync\([^;]*hiddenSpawnSyncOptions\(/gs)?.length ?? 0;

    assert.ok(spawnSyncCalls > 0, "proc.ts should own synchronous subprocess launches");
    assert.equal(guardedSpawnSyncCalls, spawnSyncCalls);
  });

  it("runs sd's own git with interlock hooks disabled so no hook subprocess is launched", () => {
    // sd's own git invocations carry an empty core.hooksPath so git skips hook
    // lookup entirely. Without it, every ref-updating op still launches the
    // interlock hook subprocess even though the hook body short-circuits, which
    // dominated interop runtime on Windows. runGitRaw prepends this via
    // trustedGitPrefix, so assert the helper mints the empty-hooksPath override.
    assert.match(procSource, /function trustedGitPrefix\(\): string\[\] \{\s*return \["-c", `core\.hooksPath=\$\{disabledGitHooksPath\(\)\}`/);
    assert.match(procSource, /spawnSync\("git", \[\.\.\.trustedGitPrefix\(\), \.\.\.args\]/);
  });

  it("launches sd vdiff through a named detached-worker seam", () => {
    assert.match(procSource, /launchDetachedVdiffWorker\s*\(/);
    assert.doesNotMatch(procSource, /launchDetachedVdiffWorker[\s\S]*?(spawnDetached|spawnBypass|vdiffDetachWorker)/);
  });

  it("routes the browser-window launch through the hidden spawn option helper", () => {
    assert.match(procSource, /spawn\(command, args, hiddenBrowserWindowSpawnOptions\(\)\)/);
  });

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

  it("has no inline real-git fallback in runGitRaw", () => {
    assert.match(procSource, /const exec = \(\): ProcResult => requireGitBackend\(\)\.run\(args, opts\);/);
    assert.doesNotMatch(procSource, /if \(activeBackend\)[\s\S]*spawnSync\("git"/);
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
