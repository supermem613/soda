import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { parseVdiffWorkerReadiness, sendVdiffWorkerReadiness } from "../../src/vdiff/session.js";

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
    const chunks: string[] = [];
    let closed = false;

    sendVdiffWorkerReadiness({
      write(chunk) {
        chunks.push(chunk);
        return true;
      },
      close() {
        closed = true;
      },
    }, {
      ok: true,
      sessionId: "session-1",
      workerPid: 123,
      url: "http://127.0.0.1:1/?token=t",
      mode: "worker",
      window: "launched",
      logPath: "log",
      sessionPath: "session",
      startedAt: "2026-01-01T00:00:00.000Z",
      readyAt: "2026-01-01T00:00:00.001Z",
    });

    assert.equal(closed, true);
    assert.equal(chunks.length, 1);
  });

  it("carries the readiness message fields ok, sessionId, workerPid, url, mode, window, logPath, sessionPath, startedAt, and readyAt", () => {
    const chunks: string[] = [];

    sendVdiffWorkerReadiness({
      write(chunk) {
        chunks.push(chunk);
        return true;
      },
    }, {
      ok: true,
      sessionId: "session-1",
      workerPid: 123,
      url: "http://127.0.0.1:1/?token=t",
      mode: "worker",
      window: "launched",
      logPath: "log",
      sessionPath: "session",
      startedAt: "2026-01-01T00:00:00.000Z",
      readyAt: "2026-01-01T00:00:00.001Z",
    });

    assert.deepEqual(parseVdiffWorkerReadiness(chunks[0] ?? ""), {
      ok: true,
      sessionId: "session-1",
      workerPid: 123,
      url: "http://127.0.0.1:1/?token=t",
      mode: "worker",
      window: "launched",
      logPath: "log",
      sessionPath: "session",
      startedAt: "2026-01-01T00:00:00.000Z",
      readyAt: "2026-01-01T00:00:00.001Z",
      launcher: undefined,
      browserPid: undefined,
      error: undefined,
      hint: undefined,
      status: undefined,
      cwd: undefined,
      repoRoot: undefined,
      idleCloseReason: undefined,
    });
  });

  it("does not expose the hidden detached worker flag in public help/schema source", () => {
    const source = readFileSync(vdiffCommandSourcePath, "utf8");

    assert.doesNotMatch(source, /--__vdiff-detach-worker|vdiffDetachWorker|hidden.*worker/i);
  });

  it("keeps live foreground launch on a worker-backed record instead of waiting for the first diff bundle", () => {
    const source = readFileSync(vdiffCommandSourcePath, "utf8");

    assert.match(source, /windowResult[\s\S]*sessionId[\s\S]*workerPid[\s\S]*logPath[\s\S]*sessionPath/);
    assert.doesNotMatch(source, /const seed = await computeFirst\(\)/);
    assert.doesNotMatch(source, /windowResult\([^)]*seed\.length/);
  });

  it("closes the parent readiness channel before returning a successful worker record", () => {
    const source = readFileSync(vdiffCommandSourcePath, "utf8");
    const blockStart = source.indexOf("if (readiness?.ok) {");

    assert.notEqual(blockStart, -1);

    const successBlockStart = source.indexOf("{", blockStart) + 1;
    const successBlockEnd = source.indexOf("}", successBlockStart);
    const successBlock = source.slice(successBlockStart, successBlockEnd);

    assert.match(successBlock, /launch\.closeReadyChannel\?\.\(\);[\s\S]*?return windowResult\(/);
  });

  it("routes live stream foreground launch through the same detached worker path", () => {
    const source = readFileSync(vdiffCommandSourcePath, "utf8");

    assert.match(source, /if \(!cmdOpts\.html && !committedPreviewMode && !cmdOpts\.internalWorker\) \{\s*return launchLiveForegroundWorker\(noWindow, path\.join\(ctx\.workspaceDir, "vdiff"\), \{ stream: activeDiffOptions\.stream, historyMax:/);
  });

  it("adds the commit-history providers only for the ... alias, but layout persistence for every live serve", () => {
    const source = readFileSync(vdiffCommandSourcePath, "utf8");
    // liveExtras always carries layoutDir so plain `sd vdiff` persists its
    // collapsible files pane; the history providers are spread in only for the
    // ... alias. Path targets and plain vdiff never get historyMode.
    assert.match(source, /const liveExtras: Partial<VdiffServerOptions> = \{\s*layoutDir: path\.join\(ctx\.workspaceDir, "vdiff"\),/);
    assert.match(source, /\.\.\.\(ellipsisAlias\s*\?\s*\{\s*historyMode: true,/);
  });

  it("carries the ... history choice across the detached worker boundary", () => {
    const commandSource = readFileSync(vdiffCommandSourcePath, "utf8");
    const routeSource = readFileSync(fileURLToPath(new URL("../../src/cli-routes/artifacts.ts", import.meta.url)), "utf8");

    // The launcher forwards a marker only for the ... alias, and the re-entered
    // worker turns that marker back into the ... target so it re-enables the pane.
    assert.match(commandSource, /history: ellipsisAlias/);
    assert.match(commandSource, /routeOpts\?\.history[\s\S]*workerArgs\.push\(INTERNAL_VDIFF_HISTORY_ARG\)/);
    assert.match(routeSource, /remaining\.includes\("--__vdiff-history"\)/);
    assert.match(routeSource, /historyMode \? VDIFF_HISTORY_TOKEN : undefined/);
  });

  it("preserves stream preview arguments when relaunching the detached worker", () => {
    const commandSource = readFileSync(vdiffCommandSourcePath, "utf8");
    const routeSource = readFileSync(fileURLToPath(new URL("../../src/cli-routes/artifacts.ts", import.meta.url)), "utf8");

    assert.match(commandSource, /routeOpts\?\.stream[\s\S]*workerArgs\.push\("--stream", routeOpts\.stream\)/);
    assert.match(routeSource, /stream:\s*optionValue\(remaining,\s*"--stream"\)/);
  });

  it("keeps worker diagnostics under soda state instead of the repo root", () => {
    const source = readFileSync(vdiffCommandSourcePath, "utf8");

    assert.match(source, /serveResult\([\s\S]*path\.join\(ctx\.workspaceDir, "vdiff"\),[\s\S]*liveExtras,\s*\)/);
    assert.doesNotMatch(source, /createWorkerDiagnosticPaths\(sessionId\);\s*try/);
  });

  it("surfaces worker bootstrap failures as failure results with session and log diagnostics", () => {
    const source = readFileSync(vdiffCommandSourcePath, "utf8");

    assert.match(source, /bootstrap.*fail|fail.*bootstrap|worker.*error|error.*worker/i);
    assert.match(source, /sessionId[\s\S]*logPath[\s\S]*sessionPath/);
  });
});
 