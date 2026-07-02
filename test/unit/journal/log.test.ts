import { strict as assert } from "node:assert";
import { appendFileSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { newJournalEventId } from "../../../src/journal/eventId.js";
import { appendRecord, readLatest, readRecords } from "../../../src/journal/log.js";
import { JOURNAL_SCHEMA_VERSION, type JournalBeginRecord, type JournalEndRecord } from "../../../src/journal/types.js";

function withJournalDir(fn: (dir: string) => void): void {
  const dir = mkdtempSync(path.join(tmpdir(), "soda-journal-log-"));
  try {
    fn(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

describe("journal log", () => {
  it("appends and reads a record round trip", () => {
    withJournalDir((dir) => {
      const begin: JournalBeginRecord = {
        v: JOURNAL_SCHEMA_VERSION,
        type: "begin",
        eventId: "event-1",
        ts: "2026-06-26T13:00:00.000Z",
        command: "sync",
        argv: ["sync"],
        cwd: dir,
        worktree: null,
        pid: 123,
      };

      appendRecord(dir, begin);

      assert.deepEqual(readRecords(dir), [begin]);
      assert.deepEqual(readLatest(dir), begin);
    });
  });

  describe("reads end records newest first", () => {
    it("returns newer end records before earlier begin records", () => {
      withJournalDir((dir) => {
        const begin: JournalBeginRecord = {
          v: JOURNAL_SCHEMA_VERSION,
          type: "begin",
          eventId: "event-1",
          ts: "2026-06-26T13:00:00.000Z",
          command: "sync",
          argv: ["sync"],
          cwd: dir,
          worktree: null,
          pid: 123,
        };
        const end: JournalEndRecord = {
          v: JOURNAL_SCHEMA_VERSION,
          type: "end",
          eventId: "event-1",
          ts: "2026-06-26T13:00:01.000Z",
          status: "ok",
          exitCode: 0,
          durationMs: 10,
        };

        appendRecord(dir, begin);
        appendRecord(dir, end);

        assert.deepEqual(readRecords(dir), [end, begin]);
      });
    });

    it("rotates before an append would exceed the segment byte limit", () => {
      withJournalDir((dir) => {
        const limits = { SEGMENT_MAX_BYTES: 1, RING_MAX_BYTES: 1024 * 1024 };

        appendRecord(dir, beginRecord("event-1", dir), limits);
        appendRecord(dir, beginRecord("event-2", dir), limits);

        assert.equal(segmentNames(dir).length, 2);
        assert.deepEqual(readRecords(dir).map((record) => record.eventId), ["event-2", "event-1"]);
      });
    });

    it("evicts old inactive segments when the ring byte limit is exceeded", () => {
      withJournalDir((dir) => {
        const limits = { SEGMENT_MAX_BYTES: 1, RING_MAX_BYTES: 1 };

        for (let i = 1; i <= 5; i += 1) {
          appendRecord(dir, beginRecord(`event-${i}`, dir), limits);
        }

        assert.deepEqual(segmentNames(dir), ["0000000005.ndjson"]);
        assert.deepEqual(readRecords(dir).map((record) => record.eventId), ["event-5"]);
      });
    });

    it("skips malformed partial lines without losing good records", () => {
      withJournalDir((dir) => {
        appendRecord(dir, beginRecord("event-1", dir));
        appendRecord(dir, beginRecord("event-2", dir));
        appendFileSync(path.join(dir, "0000000001.ndjson"), "{\"type\":\"begin\"", "utf8");

        assert.deepEqual(readRecords(dir).map((record) => record.eventId), ["event-2", "event-1"]);
      });
    });

    it("fails open when the requested journal root cannot be a directory", () => {
      withJournalDir((dir) => {
        const blockedDir = path.join(dir, "not-a-directory");
        writeFileSync(blockedDir, "already a file", "utf8");

        assert.doesNotThrow(() => appendRecord(blockedDir, beginRecord("event-1", dir)));
        assert.deepEqual(readRecords(blockedDir), []);
      });
    });

    it("creates random UUID event ids", () => {
      const first = newJournalEventId();
      const second = newJournalEventId();

      assert.match(first, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i);
      assert.notEqual(first, second);
    });

    it("stores argv verbatim because the log is local-only", () => {
      withJournalDir((dir) => {
        const argv = ["login", "--token", "******"];
        appendRecord(dir, { ...beginRecord("event-1", dir), argv });

        const record = readLatest(dir);

        assert.ok(record?.type === "begin");
        assert.deepEqual(record.argv, argv);
      });
    });

    it("caps output previews before writing records", () => {
      withJournalDir((dir) => {
        const record: JournalEndRecord = {
          v: JOURNAL_SCHEMA_VERSION,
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

  function beginRecord(eventId: string, dir: string): JournalBeginRecord {
    return {
      v: JOURNAL_SCHEMA_VERSION,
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
});
