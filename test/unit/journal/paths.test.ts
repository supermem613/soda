import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { journalDir } from "../../../src/journal/paths.js";
import { readUndoHistory, undoHistoryPath } from "../../../src/journal/undo.js";

function withWorkspaceDir(fn: (workspaceDir: string) => void): void {
  const workspaceDir = mkdtempSync(path.join(tmpdir(), "soda-journal-paths-"));
  try {
    fn(workspaceDir);
  } finally {
    rmSync(workspaceDir, { recursive: true, force: true });
  }
}

function writeFile(file: string, content: string): void {
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, content, "utf8");
}

function sha256(content: string): string {
  return createHash("sha256").update(content, "utf8").digest("hex");
}

describe("journal path migration", () => {
  it("migrates legacy blackbox data into the journal dir without deleting the legacy tree", () => {
    withWorkspaceDir((workspaceDir) => {
      const legacyRoot = path.join(workspaceDir, "blackbox");
      const journalRoot = path.join(workspaceDir, "journal");

      writeFile(path.join(legacyRoot, "records", "events.ndjson"), "legacy record\n");
      writeFile(path.join(legacyRoot, "imports", "import.json"), '{"kind":"import"}\n');
      writeFile(path.join(legacyRoot, "undo", "history.json"), JSON.stringify({ version: 1, undo: [], redo: [] }, null, 2));
      writeFile(path.join(legacyRoot, "undo", "snapshots", "snapshot-1"), "snapshot content\n");

      const resolvedJournalDir = journalDir(workspaceDir);

      assert.equal(resolvedJournalDir, journalRoot);
      assert.equal(readFileSync(path.join(journalRoot, "records", "events.ndjson"), "utf8"), "legacy record\n");
      assert.equal(readFileSync(path.join(journalRoot, "imports", "import.json"), "utf8"), '{"kind":"import"}\n');
      assert.equal(readFileSync(path.join(journalRoot, "undo", "history.json"), "utf8"), JSON.stringify({ version: 1, undo: [], redo: [] }, null, 2));
      assert.equal(readFileSync(path.join(journalRoot, "undo", "snapshots", "snapshot-1"), "utf8"), "snapshot content\n");
      assert.equal(sha256(readFileSync(path.join(legacyRoot, "records", "events.ndjson"), "utf8")), sha256(readFileSync(path.join(journalRoot, "records", "events.ndjson"), "utf8")));
      assert.equal(undoHistoryPath(workspaceDir), path.join(journalRoot, "undo", "history.json"));
      assert.deepEqual(readUndoHistory(workspaceDir).undo, []);
      assert.deepEqual(readUndoHistory(workspaceDir).redo, []);
      assert.equal(readFileSync(path.join(legacyRoot, "records", "events.ndjson"), "utf8"), "legacy record\n");
    });
  });

  it("uses an existing journal dir without re-migrating from blackbox", () => {
    withWorkspaceDir((workspaceDir) => {
      const legacyRoot = path.join(workspaceDir, "blackbox");
      const journalRoot = path.join(workspaceDir, "journal");

      writeFile(path.join(legacyRoot, "records", "events.ndjson"), "legacy record\n");
      writeFile(path.join(journalRoot, "records", "events.ndjson"), "journal record\n");

      assert.equal(journalDir(workspaceDir), journalRoot);
      assert.equal(readFileSync(path.join(journalRoot, "records", "events.ndjson"), "utf8"), "journal record\n");
    });
  });
});
