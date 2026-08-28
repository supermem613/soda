import { strict as assert } from "node:assert";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { runJournal } from "../../../src/commands/journal.js";
import type { SdGlobalOpts } from "../../../src/domain/types.js";
import { appendRecord } from "../../../src/journal/log.js";
import { journalDir } from "../../../src/journal/paths.js";
import { JOURNAL_SCHEMA_VERSION, type JournalBeginRecord, type JournalEndRecord } from "../../../src/journal/types.js";
import { readUndoHistory, undoHistoryPath } from "../../../src/journal/undo.js";

async function withWorkspaceDir(fn: (workspaceDir: string) => Promise<void>): Promise<void> {
  const workspaceDir = mkdtempSync(path.join(tmpdir(), "soda-journal-command-"));
  try {
    await fn(workspaceDir);
  } finally {
    rmSync(workspaceDir, { recursive: true, force: true });
  }
}

function writeJournalOperation(workspaceDir: string, eventId: string, command: string, status: "ok" | "error", undoEligible: boolean): void {
  const dir = journalDir(workspaceDir);
  const begin: JournalBeginRecord = {
    v: JOURNAL_SCHEMA_VERSION,
    type: "begin",
    eventId,
    ts: `2026-01-01T00:00:${String(eventId.endsWith("2") ? "02" : "01")}.000Z`,
    command,
    argv: [command],
    cwd: workspaceDir,
    worktree: "wt-1",
    pid: 1,
    undo: { eligible: undoEligible, reason: undoEligible ? undefined : "not eligible" },
  };
  appendRecord(dir, begin);
  const end: JournalEndRecord = {
    v: JOURNAL_SCHEMA_VERSION,
    type: "end",
    eventId,
    ts: `2026-01-01T00:00:${String(eventId.endsWith("2") ? "03" : "02")}.000Z`,
    status,
    exitCode: status === "ok" ? 0 : 1,
    durationMs: 1000,
    errorMessage: status === "ok" ? undefined : "boom",
  };
  appendRecord(dir, end);
}

function writeUndoHistory(workspaceDir: string): void {
  const historyPath = path.join(journalDir(workspaceDir), "undo", "history.json");
  mkdirSync(path.dirname(historyPath), { recursive: true });
  const history = {
    version: 1,
    undo: [{
      eventId: "evt-1",
      command: "submit",
      argv: ["submit"],
      worktree: "wt-1",
      status: "ok" as const,
      recordedAt: "2026-01-01T00:00:02.000Z",
      before: { file: "before", rel: "undo/snapshots/evt-1-before", stateHash: "abc" },
      after: { file: "after", rel: "undo/snapshots/evt-1-after", stateHash: "def" },
    }],
    redo: [{
      eventId: "evt-2",
      command: "pull",
      argv: ["pull"],
      worktree: "wt-1",
      status: "error" as const,
      recordedAt: "2026-01-01T00:00:03.000Z",
      before: { file: "before", rel: "undo/snapshots/evt-2-before", stateHash: "ghi" },
      after: { file: "after", rel: "undo/snapshots/evt-2-after", stateHash: "jkl" },
    }],
  };
  writeFileSync(historyPath, `${JSON.stringify(history, null, 2)}\n`, "utf8");
}

function globalsFor(workspaceDir: string): SdGlobalOpts {
  return /* SAFETY: asserted as SdGlobalOpts. */ { workingDir: workspaceDir } as SdGlobalOpts;
}

describe("journal undo command helpers", () => {
  it("reads undo history from the journal dir", () => {
    withWorkspaceDir(async (workspaceDir) => {
      const historyPath = path.join(workspaceDir, "journal", "undo", "history.json");
      mkdirSync(path.dirname(historyPath), { recursive: true });
      const historyBody = JSON.stringify({ version: 1, undo: [{ eventId: "evt-1", command: "submit", argv: ["submit"], worktree: null, status: "ok", recordedAt: "2026-01-01T00:00:00.000Z", before: { file: "before", rel: "undo/snapshots/evt-before", stateHash: "abc" }, after: { file: "after", rel: "undo/snapshots/evt-after", stateHash: "def" } }], redo: [] }, null, 2);
      writeFileSync(historyPath, historyBody, "utf8");

      const journalRoot = journalDir(workspaceDir);
      const history = readUndoHistory(workspaceDir);

      assert.equal(undoHistoryPath(workspaceDir), path.join(journalRoot, "undo", "history.json"));
      assert.equal(history.undo.length, 1);
      assert.equal(history.undo[0].command, "submit");
      assert.equal(history.redo.length, 0);
      assert.equal(path.join(journalRoot, "undo", "history.json"), undoHistoryPath(workspaceDir));
    });
  });

  it("returns list and detail payloads shaped for journal operations", async () => {
    await withWorkspaceDir(async (workspaceDir) => {
      writeJournalOperation(workspaceDir, "evt-1", "submit", "ok", true);
      writeJournalOperation(workspaceDir, "evt-2", "pull", "error", false);

      const listResult = await runJournal(globalsFor(workspaceDir), undefined, { limit: "1", command: "submit", status: "ok" });
      const listPayload = /* SAFETY: asserted as { count: number; operations: Array<{ eventId: string; command: string; undoable: boolean }> }. */ listResult.data as { count: number; operations: Array<{ eventId: string; command: string; undoable: boolean }> };
      assert.equal(listPayload.count, 1);
      assert.equal(listPayload.operations[0].eventId, "evt-1");
      assert.equal(listPayload.operations[0].command, "submit");
      assert.equal(listPayload.operations[0].undoable, true);

      const detailResult = await runJournal(globalsFor(workspaceDir), "evt-2", {});
      const detailPayload = /* SAFETY: asserted as { eventId: string; operation: { eventId: string; status: "ok" | "error" | null } | null }. */ detailResult.data as { eventId: string; operation: { eventId: string; status: "ok" | "error" | null } | null };
      assert.equal(detailPayload.eventId, "evt-2");
      assert.equal(detailPayload.operation?.status, "error");
    });
  });

  it("surfaces undoable and redoable journal operations", async () => {
    await withWorkspaceDir(async (workspaceDir) => {
      writeJournalOperation(workspaceDir, "evt-1", "submit", "ok", true);
      writeJournalOperation(workspaceDir, "evt-2", "pull", "error", false);
      writeUndoHistory(workspaceDir);

      const undoableResult = await runJournal(globalsFor(workspaceDir), "undoable", { limit: "1" });
      const undoablePayload = /* SAFETY: asserted as { count: number; operations: Array<{ eventId: string; undoable: boolean }> }. */ undoableResult.data as { count: number; operations: Array<{ eventId: string; undoable: boolean }> };
      assert.equal(undoablePayload.count, 1);
      assert.equal(undoablePayload.operations[0].eventId, "evt-1");
      assert.equal(undoablePayload.operations[0].undoable, true);

      const redoableResult = await runJournal(globalsFor(workspaceDir), "redoable", {});
      const redoablePayload = /* SAFETY: asserted as { count: number; operations: Array<{ eventId: string; redoable: boolean }> }. */ redoableResult.data as { count: number; operations: Array<{ eventId: string; redoable: boolean }> };
      assert.equal(redoablePayload.count, 1);
      assert.equal(redoablePayload.operations[0].eventId, "evt-2");
      assert.equal(redoablePayload.operations[0].redoable, true);
    });
  });

  it("surfaces error diagnostics in operation detail", async () => {
    await withWorkspaceDir(async (workspaceDir) => {
      const dir = journalDir(workspaceDir);
      appendRecord(dir, {
        v: JOURNAL_SCHEMA_VERSION,
        type: "begin",
        eventId: "evt-lock",
        ts: "2026-01-01T00:00:01.000Z",
        command: "sync",
        argv: ["sync"],
        cwd: workspaceDir,
        worktree: "wt-1",
        pid: 1,
      });
      appendRecord(dir, /* SAFETY: asserted as JournalEndRecord. */ {
        v: JOURNAL_SCHEMA_VERSION,
        type: "end",
        eventId: "evt-lock",
        ts: "2026-01-01T00:00:02.000Z",
        status: "error",
        exitCode: 2,
        durationMs: 1000,
        errorMessage: "Unable to update lock within the stale threshold",
        error: {
          name: "Error",
          code: "ECOMPROMISED",
          stack: [
            "Error: Unable to update lock within the stale threshold",
            "    at C:\\Users\\marcusm\\repos\\soda\\node_modules\\proper-lockfile\\lib\\lockfile.js:136:25",
          ].join("\n"),
        },
      } as JournalEndRecord);

      const detailResult = await runJournal(globalsFor(workspaceDir), "evt-lock", {});
      const detailPayload = /* SAFETY: asserted as { operation: { error?: { name?: string; code?: string; stack?: string } } | null; }. */ detailResult.data as {
        operation: { error?: { name?: string; code?: string; stack?: string } } | null;
      };
      assert.equal(detailPayload.operation?.error?.name, "Error");
      assert.equal(detailPayload.operation?.error?.code, "ECOMPROMISED");
      assert.match(detailPayload.operation?.error?.stack ?? "", /proper-lockfile\\lib\\lockfile\.js:136:25/);
    });
  });

  it("exports and imports journal archives", async () => {
    await withWorkspaceDir(async (workspaceDir) => {
      writeJournalOperation(workspaceDir, "evt-1", "submit", "ok", true);
      writeJournalOperation(workspaceDir, "evt-2", "pull", "error", false);
      const outputFile = path.join(workspaceDir, "journal-export.zip");

      const exportResult = await runJournal(globalsFor(workspaceDir), "export", { output: outputFile });
      const exportPayload = /* SAFETY: asserted as { file: string; entries: number; records: number }. */ exportResult.data as { file: string; entries: number; records: number };
      assert.equal(exportPayload.file, outputFile);
      assert.equal(exportPayload.records, 4);
      assert.ok(exportPayload.entries > 0);

      const importWorkspaceDir = mkdtempSync(path.join(tmpdir(), "soda-journal-import-"));
      try {
        const importResult = await runJournal(globalsFor(importWorkspaceDir), "import", { from: outputFile });
        const importPayload = /* SAFETY: asserted as { importedDir: string; entries: number; records: number }. */ importResult.data as { importedDir: string; entries: number; records: number };
        assert.equal(importPayload.importedDir, path.join(importWorkspaceDir, "journal"));
        assert.equal(importPayload.records, 4);
        assert.ok(importPayload.entries > 0);
      } finally {
        rmSync(importWorkspaceDir, { recursive: true, force: true });
      }
    });
  });
});
