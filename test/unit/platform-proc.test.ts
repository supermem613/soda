import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import {
  hiddenBrowserWindowSpawnOptions,
  hiddenSpawnSyncOptions,
  runSetup,
  setGitBackend,
  trustedGitConfigArgs,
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
    // dominated interop runtime on Windows.
    assert.match(source, /spawnSync\("git", \["-c", `core\.hooksPath=\$\{disabledGitHooksPath\(\)\}`/);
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

  it("bypasses the sd git-interlock hooks for its own trusted git invocations", () => {
    const args = trustedGitConfigArgs();

    // sd's own git calls carry allow=true so the interlock hook exits 0, AND
    // point core.hooksPath at an empty directory so git never launches the
    // POSIX-shell hook subprocess at all. On Windows that hook launch adds
    // ~1-2s to every ref transaction (e.g. submit's update-ref).
    const joined = args.join(" ");
    assert.match(joined, /-c soda\.gitInterlock\.allow=true/);
    assert.match(joined, /-c core\.hooksPath=/);

    const hooksValue = args.find((a) => a.startsWith("core.hooksPath="))!;
    assert.doesNotMatch(hooksValue, /\\/, "hooks path must use forward slashes so git config does not treat backslashes as escapes");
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
