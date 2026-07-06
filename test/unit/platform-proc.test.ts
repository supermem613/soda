import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  hiddenBrowserWindowSpawnOptions,
  hiddenSpawnSyncOptions,
  runSetup,
} from "../../src/platform/proc.js";

const procSourcePath = fileURLToPath(new URL("../../src/platform/proc.ts", import.meta.url));
const vdiffCommandSourcePath = fileURLToPath(new URL("../../src/commands/vdiff.ts", import.meta.url));

describe("platform process seam", () => {
  it("routes synchronous subprocess launches through the hidden spawn option helper", () => {
    const source = readFileSync(procSourcePath, "utf8");
    const spawnSyncCalls = source.match(/spawnSync\(/g)?.length ?? 0;
    const guardedSpawnSyncCalls = source.match(/spawnSync\([^;]*hiddenSpawnSyncOptions\(/gs)?.length ?? 0;

    assert.ok(spawnSyncCalls > 0, "proc.ts should own synchronous subprocess launches");
    assert.equal(guardedSpawnSyncCalls, spawnSyncCalls);
  });

  it("runs sd's own git with interlock hooks disabled so no hook subprocess is launched", () => {
    const source = readFileSync(procSourcePath, "utf8");

    // sd's own git invocations carry an empty core.hooksPath so git skips hook
    // lookup entirely. Without it, every ref-updating op still launches the
    // interlock hook subprocess even though the hook body short-circuits, which
    // dominated interop runtime on Windows. runGitRaw prepends this via
    // trustedGitPrefix, so assert the helper mints the empty-hooksPath override.
    assert.match(source, /function trustedGitPrefix\(\): string\[\] \{\s*return \["-c", `core\.hooksPath=\$\{disabledGitHooksPath\(\)\}`/);
    assert.match(source, /spawnSync\("git", \[\.\.\.trustedGitPrefix\(\), \.\.\.args\]/);
  });

  it("does not respawn sd vdiff as a detached worker", () => {
    const procSource = readFileSync(procSourcePath, "utf8");
    const vdiffSource = readFileSync(vdiffCommandSourcePath, "utf8");

    assert.doesNotMatch(procSource, /spawnDetached/);
    assert.doesNotMatch(vdiffSource, /spawnDetachedVdiffWorker|vdiffDetachWorker|--__vdiff-detach-worker/);
  });

  it("routes the browser-window launch through the hidden spawn option helper", () => {
    const source = readFileSync(procSourcePath, "utf8");

    assert.match(source, /spawn\(command, args, hiddenBrowserWindowSpawnOptions\(\)\)/);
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
    const source = readFileSync(procSourcePath, "utf8");

    assert.match(source, /const exec = \(\): ProcResult => requireGitBackend\(\)\.run\(args, opts\);/);
    assert.doesNotMatch(source, /if \(activeBackend\)[\s\S]*spawnSync\("git"/);
  });

  it("routes package-manager setup through the runner-installed backend", () => {
    const result = runSetup("npm", ["ci"], "/x");

    assert.deepEqual(result, { status: 0, stdout: "", stderr: "" });
  });

});
