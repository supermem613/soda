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

function endRecordWithPreview(eventId: string, outputPreview: string): EndRecord {
  return { ...endRecord(eventId), outputPreview };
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

  it("exposes a parsed outputPreviewJson when the end record output is JSON", () => {
    withRepo((repoRoot) => {
      const dir = join(repoRoot, ".sd", "blackbox");
      const preview = '{"ok":true,"command":"opened","data":[]}\n';
      appendRecord(dir, beginRecord("event-1", repoRoot, "opened"));
      appendRecord(dir, endRecordWithPreview("event-1", preview));

      const latest = runBlackbox({ workingDir: repoRoot }, "latest", {});
      const record = (latest.data as { record: Record<string, unknown> }).record;
      // Raw preview is preserved for scripts; the structured field is added for renderers.
      assert.equal(record.outputPreview, preview);
      assert.deepEqual(record.outputPreviewJson, { ok: true, command: "opened", data: [] });

      const shown = runBlackbox({ workingDir: repoRoot }, "show", {});
      const records = (shown.data as { records: Array<Record<string, unknown>> }).records;
      assert.deepEqual(records[0].outputPreviewJson, { ok: true, command: "opened", data: [] });
    });
  });

  it("omits outputPreviewJson when the end record output is not JSON", () => {
    withRepo((repoRoot) => {
      const dir = join(repoRoot, ".sd", "blackbox");
      appendRecord(dir, beginRecord("event-1", repoRoot, "opened"));
      appendRecord(dir, endRecordWithPreview("event-1", "plain text, not json"));

      const latest = runBlackbox({ workingDir: repoRoot }, "latest", {});
      const record = (latest.data as { record: Record<string, unknown> }).record;
      assert.equal(record.outputPreview, "plain text, not json");
      assert.equal("outputPreviewJson" in record, false);
    });
  });
});
