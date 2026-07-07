import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const vdiffCommandSourcePath = fileURLToPath(new URL("../../src/commands/vdiff.ts", import.meta.url));
const procSourcePath = fileURLToPath(new URL("../../src/platform/proc.ts", import.meta.url));

describe("vdiff worker seam", () => {
  it("uses hidden Windows spawn options, detached/unref behavior, and a readiness channel for the detached worker seam", () => {
    const source = readFileSync(procSourcePath, "utf8");

    assert.match(source, /launchDetachedVdiffWorker[\s\S]*hiddenBrowserWindowSpawnOptions\(\)/);
    assert.match(source, /launchDetachedVdiffWorker[\s\S]*detached:\s*true/);
    assert.match(source, /launchDetachedVdiffWorker[\s\S]*unref\(\)/);
    assert.match(source, /launchDetachedVdiffWorker[\s\S]*readyChannel/);
  });

  it("closes the readiness handshake channel after sending a readiness message", () => {
    const source = readFileSync(vdiffCommandSourcePath, "utf8");

    assert.match(source, /readyChannel\.close\(\)/);
    assert.match(source, /const\s+readyMessage\s*=\s*\{/);
  });

  it("carries the readiness message fields ok, sessionId, workerPid, url, mode, window, logPath, sessionPath, startedAt, and readyAt", () => {
    const source = readFileSync(vdiffCommandSourcePath, "utf8");

    assert.match(
      source,
      /readyMessage\s*=\s*\{[\s\S]*?\bok\b[\s\S]*?\bsessionId\b[\s\S]*?\bworkerPid\b[\s\S]*?\burl\b[\s\S]*?\bmode\b[\s\S]*?\bwindow\b[\s\S]*?\blogPath\b[\s\S]*?\bsessionPath\b[\s\S]*?\bstartedAt\b[\s\S]*?\breadyAt\b/
    );
  });

  it("does not expose the hidden detached worker flag in public help/schema source", () => {
    const source = readFileSync(vdiffCommandSourcePath, "utf8");

    assert.doesNotMatch(source, /--__vdiff-detach-worker|vdiffDetachWorker|hidden.*worker/i);
  });
});
