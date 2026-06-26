import { strict as assert } from "node:assert";
import { appendFileSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import { newEventId } from "../../../src/blackbox/eventId.js";
import { appendRecord, readLatest, readRecords } from "../../../src/blackbox/log.js";
import { BLACKBOX_SCHEMA_VERSION, type BeginRecord, type EndRecord } from "../../../src/blackbox/types.js";

function withBlackboxDir(fn: (dir: string) => void): void {
  const dir = mkdtempSync(join(tmpdir(), "sd-blackbox-"));
  try {
    fn(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

describe("blackbox log", () => {
  it("appends and reads a record round trip", () => {
    withBlackboxDir((dir) => {
      const record: BeginRecord = {
        v: BLACKBOX_SCHEMA_VERSION,
        type: "begin",
        eventId: "event-1",
        ts: "2026-06-26T13:00:00.000Z",
        command: "sync",
        argv: ["sync"],
        cwd: dir,
        worktree: null,
        pid: 123,
      };

      appendRecord(dir, record);

      assert.deepEqual(readRecords(dir), [record]);
    });
  });

  it("returns records newest first across begin and end records", () => {
    withBlackboxDir((dir) => {
      const begin = beginRecord("event-1", dir);
      const end: EndRecord = {
        v: BLACKBOX_SCHEMA_VERSION,
        type: "end",
        eventId: "event-1",
        ts: "2026-06-26T13:00:01.000Z",
        status: "ok",
        exitCode: 0,
        durationMs: 1000,
      };

      appendRecord(dir, begin);
      appendRecord(dir, end);

      assert.deepEqual(readRecords(dir), [end, begin]);
      assert.deepEqual(readLatest(dir), end);
      assert.deepEqual(readRecords(dir, 1), [end]);
    });
  });

  it("rotates before an append would exceed the segment byte limit", () => {
    withBlackboxDir((dir) => {
      const limits = { SEGMENT_MAX_BYTES: 1, RING_MAX_BYTES: 1024 * 1024 };

      appendRecord(dir, beginRecord("event-1", dir), limits);
      appendRecord(dir, beginRecord("event-2", dir), limits);

      assert.equal(segmentNames(dir).length, 2);
      assert.deepEqual(readRecords(dir).map((record) => record.eventId), ["event-2", "event-1"]);
    });
  });

  it("evicts old inactive segments when the ring byte limit is exceeded", () => {
    withBlackboxDir((dir) => {
      const limits = { SEGMENT_MAX_BYTES: 1, RING_MAX_BYTES: 1 };

      for (let i = 1; i <= 5; i += 1) {
        appendRecord(dir, beginRecord(`event-${i}`, dir), limits);
      }

      assert.deepEqual(segmentNames(dir), ["0000000005.ndjson"]);
      assert.deepEqual(readRecords(dir).map((record) => record.eventId), ["event-5"]);
    });
  });

  it("skips malformed partial lines without losing good records", () => {
    withBlackboxDir((dir) => {
      appendRecord(dir, beginRecord("event-1", dir));
      appendRecord(dir, beginRecord("event-2", dir));
      appendFileSync(join(dir, "0000000001.ndjson"), "{\"type\":\"begin\"", "utf8");

      assert.deepEqual(readRecords(dir).map((record) => record.eventId), ["event-2", "event-1"]);
    });
  });

  it("fails open when the requested blackbox root cannot be a directory", () => {
    withBlackboxDir((dir) => {
      const blockedDir = join(dir, "not-a-directory");
      writeFileSync(blockedDir, "already a file", "utf8");

      assert.doesNotThrow(() => appendRecord(blockedDir, beginRecord("event-1", dir)));
      assert.deepEqual(readRecords(blockedDir), []);
    });
  });

  it("creates random UUID event ids", () => {
    const first = newEventId();
    const second = newEventId();

    assert.match(first, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i);
    assert.notEqual(first, second);
  });

  it("stores argv verbatim because the log is local-only", () => {
    withBlackboxDir((dir) => {
      const argv = ["login", "--token", "ghp_abcdefghijklmnopqrstuvwxyz0123456789"];
      appendRecord(dir, { ...beginRecord("event-1", dir), argv });

      const record = readLatest(dir);

      assert.ok(record?.type === "begin");
      assert.deepEqual(record.argv, argv);
    });
  });

  it("caps output previews before writing records", () => {
    withBlackboxDir((dir) => {
      const record: EndRecord = {
        v: BLACKBOX_SCHEMA_VERSION,
        type: "end",
        eventId: "event-1",
        ts: "2026-06-26T13:00:01.000Z",
        status: "error",
        exitCode: 1,
        durationMs: 1000,
        outputPreview: "abcdef",
      };

      appendRecord(dir, record, { OUTPUT_PREVIEW_CAP_BYTES: 3 });

      const latest = readLatest(dir);
      assert.ok(latest?.type === "end");
      assert.equal(latest.outputPreview, "abc");
    });
  });
});

function beginRecord(eventId: string, dir: string): BeginRecord {
  return {
    v: BLACKBOX_SCHEMA_VERSION,
    type: "begin",
    eventId,
    ts: "2026-06-26T13:00:00.000Z",
    command: "sync",
    argv: ["sync"],
    cwd: dir,
    worktree: null,
    pid: 123,
  };
}

function segmentNames(dir: string): string[] {
  return readdirSync(dir).filter((name) => name.endsWith(".ndjson")).sort();
}
