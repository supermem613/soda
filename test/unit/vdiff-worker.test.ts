import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { parseVdiffWorkerReadiness, sendVdiffWorkerReadiness } from "../../src/vdiff/session.js";

describe("vdiff worker seam", () => {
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
});
