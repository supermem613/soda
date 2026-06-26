import { strict as assert } from "node:assert";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";

import { appendRecord } from "../../../src/blackbox/log.js";
import { BLACKBOX_SCHEMA_VERSION, type BeginRecord, type EndRecord } from "../../../src/blackbox/types.js";
import { SodaError } from "../../../src/errors.js";
import { runBlackbox } from "../../../src/commands/blackbox.js";

function withRepo(fn: (repoRoot: string) => void): void {
  const repoRoot = mkdtempSync(join(tmpdir(), "sd-blackbox-command-"));
  try {
    mkdirSync(join(repoRoot, ".git"));
    fn(repoRoot);
  } finally {
    rmSync(repoRoot, { recursive: true, force: true });
  }
}

function beginRecord(eventId: string, cwd: string, command: string): BeginRecord {
  return {
    v: BLACKBOX_SCHEMA_VERSION,
    type: "begin",
    eventId,
    ts: "2026-06-26T13:00:00.000Z",
    command,
    argv: [command],
    cwd,
    worktree: "main",
    pid: 123,
  };
}

function endRecord(eventId: string): EndRecord {
  return {
    v: BLACKBOX_SCHEMA_VERSION,
    type: "end",
    eventId,
    ts: "2026-06-26T13:00:01.000Z",
    status: "ok",
    exitCode: 0,
    durationMs: 10,
  };
}

describe("blackbox command", () => {
  it("shows recent records newest first with a limit", () => {
    withRepo((repoRoot) => {
      const dir = join(repoRoot, ".sd", "blackbox");
      appendRecord(dir, beginRecord("event-1", repoRoot, "opened"));
      appendRecord(dir, endRecord("event-1"));
      appendRecord(dir, beginRecord("event-2", repoRoot, "diff"));

      const result = runBlackbox({ workingDir: repoRoot }, "show", { limit: "2" });

      assert.equal(result.command, "blackbox");
      assert.deepEqual(result.data, {
        count: 2,
        records: [beginRecord("event-2", repoRoot, "diff"), endRecord("event-1")],
      });
    });
  });

  it("returns the latest record", () => {
    withRepo((repoRoot) => {
      const dir = join(repoRoot, ".sd", "blackbox");
      appendRecord(dir, beginRecord("event-1", repoRoot, "opened"));
      appendRecord(dir, endRecord("event-1"));

      const result = runBlackbox({ workingDir: repoRoot }, "latest", {});

      assert.deepEqual(result.data, { record: endRecord("event-1") });
    });
  });

  it("rejects an unknown operation with a clear hint", () => {
    withRepo((repoRoot) => {
      assert.throws(
        () => runBlackbox({ workingDir: repoRoot }, "wat", {}),
        (err: unknown) =>
          err instanceof SodaError &&
          err.sdMessage === 'soda: unknown blackbox operation "wat".' &&
          err.hint === "Use one of: show, latest.",
      );
    });
  });
});
