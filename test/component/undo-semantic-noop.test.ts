import { strict as assert } from "node:assert";
import { test } from "node:test";

import {
  beginUndoCapture,
  finishUndoCapture,
  readUndoHistory,
  undoLast,
} from "../../src/journal/undo.js";
import { fs } from "../../src/platform/hostFs.js";
import {
  changeStreamContent,
  createUndoSemanticNoopFixture,
  rewriteStreamTimestamps,
  snapshotNames,
} from "./undo-semantic-noop-fixture.js";

test("U2 timestamp-only churn records no undo entry; real change still records one", async () => {
  const fixture = createUndoSemanticNoopFixture();
  try {
    const originalStreams = fs.readFileSync(fixture.streamsPath, "utf8");
    const beforeReal = readUndoHistory(fixture.workspaceDir).undo.length;
    const realHandle = beginUndoCapture(fixture, "submit", [], "real-change");
    changeStreamContent(fixture);
    const realOutcome = finishUndoCapture(fixture, "real-change", "submit", [], "main", "ok", realHandle);

    assert.equal(realOutcome.eligible, true, "real stream content remains undoable");
    assert.equal(readUndoHistory(fixture.workspaceDir).undo.length, beforeReal + 1);
    await undoLast(fixture, "real-change");
    assert.equal(fs.readFileSync(fixture.streamsPath, "utf8"), originalStreams, "undo restores exact stream bytes");

    const beforeVolatile = readUndoHistory(fixture.workspaceDir).undo.length;
    const snapshotsBeforeVolatile = snapshotNames(fixture);
    const volatileHandle = beginUndoCapture(fixture, "pull", [], "volatile-only");
    rewriteStreamTimestamps(fixture);
    const volatileOutcome = finishUndoCapture(fixture, "volatile-only", "pull", [], "main", "ok", volatileHandle);

    assert.equal(
      readUndoHistory(fixture.workspaceDir).undo.length,
      beforeVolatile,
      "undo.length increased by 1 after a volatile-only churn (expected 0 delta)",
    );
    assert.equal(volatileOutcome.eligible, false, "timestamp-only churn is a semantic no-op");
    assert.deepEqual(snapshotNames(fixture), snapshotsBeforeVolatile);
  } finally {
    fs.rmSync(fixture.rootDir, { recursive: true, force: true });
  }
});
