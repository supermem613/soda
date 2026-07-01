import { strict as assert } from "node:assert";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { journalDir } from "../../../src/journal/paths.js";
import { readUndoHistory, undoHistoryPath } from "../../../src/journal/undo.js";

function withWorkspaceDir(fn: (workspaceDir: string) => void): void {
  const workspaceDir = mkdtempSync(path.join(tmpdir(), "soda-journal-command-"));
  try {
    fn(workspaceDir);
  } finally {
    rmSync(workspaceDir, { recursive: true, force: true });
  }
}

describe("journal undo command helpers", () => {
  it("reads a migrated legacy undo history from the journal dir", () => {
    withWorkspaceDir((workspaceDir) => {
      const historyPath = path.join(workspaceDir, "blackbox", "undo", "history.json");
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
});
