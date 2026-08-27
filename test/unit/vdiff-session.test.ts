import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { emitWorkerReadiness } from "../../src/commands/vdiff.js";
import { parseVdiffWorkerReadiness, type VdiffWorkerReadyChannel } from "../../src/vdiff/session.js";

function withTempDir<T>(fn: (dir: string) => T): T {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-session-"));
  try {
    return fn(dir);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

type SessionDiagnosticsPathResultContract = { sessionPath: string; logPath: string };
function sessionDiagnosticsPath(sessionId: string, cwd: string): SessionDiagnosticsPathResultContract {
  const suffix = sessionId.replace(/[^a-z0-9._-]+/gi, "-").toLowerCase();
  return {
    sessionPath: path.join(cwd, `.sd-vdiff-${suffix}.json`),
    logPath: path.join(cwd, `.sd-vdiff-${suffix}.log`),
  };
}

describe("vdiff session lifecycle diagnostics", () => {
  it("writes session diagnostics for each lifecycle status and preserves the readiness payload", () => {
    withTempDir((dir) => {
      const channel: VdiffWorkerReadyChannel = {
        write(_chunk: string): boolean {
          return true;
        },
      };

      for (const status of ["starting", "server-ready", "window-launched", "window-unavailable", "serving", "idle-closed", "failed"]) {
        const sessionId = `session-${status}`;
        const paths = sessionDiagnosticsPath(sessionId, dir);
        const payload = {
          ok: status !== "failed",
          status,
          sessionId,
          workerPid: 1000 + status.length,
          url: `http://127.0.0.1:5050/?token=${status}`,
          mode: "worker",
          window: status === "window-launched" ? "launched" : "unavailable",
          logPath: paths.logPath,
          sessionPath: paths.sessionPath,
          startedAt: new Date("2024-01-01T00:00:00.000Z").toISOString(),
          readyAt: new Date("2024-01-01T00:00:01.000Z").toISOString(),
          launcher: status === "window-launched" ? "Microsoft Edge" : undefined,
          browserPid: status === "window-launched" ? 1234 : undefined,
          error: status === "failed" ? "worker boot failed" : undefined,
          hint: status === "failed" ? "worker bootstrap failed" : undefined,
          cwd: dir,
          repoRoot: dir,
          idleCloseReason: status === "idle-closed" ? "heartbeat" : undefined,
        };

        emitWorkerReadiness(channel, payload);

        assert.ok(fs.existsSync(paths.sessionPath), `expected ${paths.sessionPath} to be written`);
        assert.ok(fs.existsSync(paths.logPath), `expected ${paths.logPath} to be written`);

        const sessionDoc = JSON.parse(fs.readFileSync(paths.sessionPath, "utf8"));
        assert.equal(sessionDoc.pid, payload.workerPid, "session diagnostics should record the worker pid");
        assert.equal(sessionDoc.cwd, dir, "session diagnostics should record cwd");
        assert.equal(sessionDoc.repoRoot, dir, "session diagnostics should record repoRoot when available");
        assert.equal(sessionDoc.url, payload.url, "session diagnostics should record the session URL");
        assert.equal(sessionDoc.status, status, "session diagnostics should record the lifecycle status");
        assert.equal(sessionDoc.launcher, payload.launcher, "session diagnostics should surface launcher result");
        assert.equal(sessionDoc.error, payload.error, "session diagnostics should surface launcher or bootstrap errors");
        assert.equal(sessionDoc.idleCloseReason, payload.idleCloseReason, "session diagnostics should capture idle close reason");

        const logText = fs.readFileSync(paths.logPath, "utf8");
        assert.match(logText, new RegExp(status), `expected ${paths.logPath} to mention the lifecycle status`);
        assert.match(logText, /workerPid|url|launcher|error|idleCloseReason/, `expected ${paths.logPath} to include the diagnostic fields`);

        const parsed = parseVdiffWorkerReadiness(`${JSON.stringify({ ...payload, sessionPath: paths.sessionPath, logPath: paths.logPath })}`);
        assert.equal(parsed?.status, status, "readiness payloads should round-trip lifecycle statuses");
      }
    });
  });

  it("prunes stale session diagnostics before a fresh lifecycle update", () => {
    withTempDir((dir) => {
      const staleId = "stale-session";
      const stalePaths = sessionDiagnosticsPath(staleId, dir);
      fs.writeFileSync(stalePaths.sessionPath, JSON.stringify({ status: "idle-closed", pid: 1111 }), "utf8");
      fs.writeFileSync(stalePaths.logPath, "old log", "utf8");
      const oldTime = new Date(Date.now() - 32 * 24 * 60 * 60 * 1000);
      fs.utimesSync(stalePaths.sessionPath, oldTime, oldTime);
      fs.utimesSync(stalePaths.logPath, oldTime, oldTime);

      const freshPaths = sessionDiagnosticsPath("fresh-session", dir);
      emitWorkerReadiness(undefined, { sessionId: "fresh-session", status: "starting", workerPid: 2222, url: "http://127.0.0.1:5050/", mode: "worker", window: "unavailable", logPath: freshPaths.logPath, sessionPath: freshPaths.sessionPath, startedAt: new Date().toISOString(), readyAt: new Date().toISOString() });

      assert.ok(!fs.existsSync(stalePaths.sessionPath), "stale session records should be pruned");
      assert.ok(!fs.existsSync(stalePaths.logPath), "stale session logs should be pruned");
    });
  });
});
