import { strict as assert } from "node:assert";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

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

  it("reads end records newest first", () => {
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
});
