import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  hiddenBrowserWindowSpawnOptions,
  hiddenSpawnSyncOptions,
  runSetup,
  setGitBackend,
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

  it("routes package-manager setup through the active backend when one is bound", () => {
    const calls: Array<{ tool: string; args: string[]; cwd: string }> = [];
    const backend = {
      run() {
        return { status: 0, stdout: Buffer.alloc(0), stderr: "" };
      },
      readHead() {
        return { sha: null, ref: null };
      },
      runSetup(tool: string, args: string[], cwd: string) {
        calls.push({ tool, args: [...args], cwd });
        return { status: 0, stdout: "", stderr: "" };
      },
    };

    setGitBackend(backend);
    try {
      const result = runSetup("npm", ["ci"], "/x");

      assert.deepEqual(calls, [{ tool: "npm", args: ["ci"], cwd: "/x" }]);
      assert.deepEqual(result, { status: 0, stdout: "", stderr: "" });
    } finally {
      setGitBackend(null);
    }
  });

});
