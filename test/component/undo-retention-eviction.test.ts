import { strict as assert } from "node:assert";
import { test } from "node:test";

import { readUndoHistory } from "../../src/journal/undo.js";
import { fs } from "../../src/platform/hostFs.js";
import {
  captureChanges,
  createUndoRetentionFixture,
  snapshotNames,
} from "./undo-retention-fixture.js";

test("undo history is bounded to maxEntries oldest-first, never below minEntries", () => {
  const fixture = createUndoRetentionFixture();
  try {
    captureChanges(fixture, 5);

    const history = readUndoHistory(fixture.workspaceDir);
    assert.equal(history.undo.length, 3, "undo.length grew past maxEntries (no eviction)");
    assert.deepEqual(
      history.undo.map((entry) => entry.eventId),
      ["capture-3", "capture-4", "capture-5"],
      "the newest undo entries are retained",
    );
    assert.deepEqual(
      snapshotNames(fixture),
      [
        "capture-3-after",
        "capture-3-before",
        "capture-4-after",
        "capture-4-before",
        "capture-5-after",
        "capture-5-before",
      ],
      "only evicted entries lose their snapshot pairs",
    );
    assert.equal(history.undo.at(-1)?.eventId, "capture-5", "the minimum retention floor preserves the newest entry");
  } finally {
    fs.rmSync(fixture.rootDir, { recursive: true, force: true });
  }
});

test("undo history evicts oldest entries under byte pressure but preserves minEntries", () => {
  const fixture = createUndoRetentionFixture({ maxEntries: 10, maxBytes: 1, minEntries: 2 });
  try {
    captureChanges(fixture, 4);

    const history = readUndoHistory(fixture.workspaceDir);
    assert.deepEqual(
      history.undo.map((entry) => entry.eventId),
      ["capture-3", "capture-4"],
      "byte pressure retains only the newest minimum entries",
    );
    assert.deepEqual(
      snapshotNames(fixture),
      ["capture-3-after", "capture-3-before", "capture-4-after", "capture-4-before"],
      "byte eviction removes only the evicted entries' snapshot pairs",
    );
  } finally {
    fs.rmSync(fixture.rootDir, { recursive: true, force: true });
  }
});
