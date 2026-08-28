import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import lockfile from "proper-lockfile";

import { readUndoHistory, redoLast, undoLast } from "../../src/journal/undo.js";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import { captureChanges, createUndoRetentionFixture } from "./undo-retention-fixture.js";

test("undo capture lease excludes concurrent reclamation", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "undo-barrier-"));
  try {
    const barrier = await import("../../src/workspace/undoBarrier.js").catch(() => null);
    let reclaimed = false;

    const proceededWhileHeld = barrier
      ? barrier.withUndoWriterLease(root, () => {
        const attempt = barrier.tryWithUndoWriterLease(root, () => {
          reclaimed = true;
        });
        return attempt.acquired;
      })
      : true;

    assert.equal(
      proceededWhileHeld,
      false,
      "reclamation proceeded while a capture lease was held (no writer+GC barrier)",
    );
    assert.equal(reclaimed, false);

    const afterRelease = barrier!.tryWithUndoWriterLease(root, () => {
      reclaimed = true;
      return "reclaimed";
    });
    assert.deepEqual(afterRelease, { acquired: true, value: "reclaimed" });
    assert.equal(reclaimed, true);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("redo lease contention leaves the workspace and history at the undone state", async () => {
  const fixture = createUndoRetentionFixture();
  try {
    captureChanges(fixture, 1);
    await undoLast(fixture, "capture-1");

    const lockDir = path.join(fixture.workspaceDir, "journal", "undo", "writer-gc-lease");
    const lockTarget = path.join(lockDir, ".lock");
    const release = lockfile.lockSync(lockTarget, /* SAFETY: asserted as Parameters<typeof lockfile.lockSync>[1]. */ {
      stale: 30_000,
      fs: getHostFs(),
    } as Parameters<typeof lockfile.lockSync>[1]);
    try {
      await assert.rejects(() => redoLast(fixture, "capture-1"));
    } finally {
      release();
    }

    assert.equal(fs.readFileSync(fixture.statePath, "utf8"), "before\n");
    const history = readUndoHistory(fixture.workspaceDir);
    assert.deepEqual(history.undo, []);
    assert.deepEqual(history.redo.map((operation) => operation.eventId), ["capture-1"]);
  } finally {
    fs.rmSync(fixture.rootDir, { recursive: true, force: true });
  }
});
