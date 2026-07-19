import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

import { fs } from "../../src/platform/hostFs.js";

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
