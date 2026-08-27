import { strict as assert } from "node:assert";
import { test } from "node:test";

import { beginUndoCapture, finishUndoCapture } from "../../src/journal/undo.js";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import {
  createUndoCleanupFixture,
  seedReachableUndoPair,
  snapshotDirectoryNames,
} from "./undo-provisional-cleanup-fixture.js";

test("U1 no-op capture leaves snapshot root at the pre-op reachable set", () => {
  const fixture = createUndoCleanupFixture();
  try {
    seedReachableUndoPair(fixture);
    const reachableBefore = snapshotDirectoryNames(fixture);

    const handle = beginUndoCapture(fixture, "submit", [], "noop");
    const outcome = finishUndoCapture(fixture, "noop", "submit", [], "main", "ok", handle);

    assert.equal(outcome.eligible, false, "the unchanged capture is classified as a no-op");
    assert.deepEqual(
      snapshotDirectoryNames(fixture),
      reachableBefore,
      "the seeded reachable pair is the complete snapshot set after a no-op",
    );
    for (const name of reachableBefore) {
      assert.ok(snapshotDirectoryNames(fixture).includes(name), `the seeded snapshot ${name} remains reachable`);
    }
  } finally {
    fs.rmSync(fixture.rootDir, { recursive: true, force: true });
  }
});

test("a failed before-snapshot preserves the pre-op reachable set", () => {
  const fixture = createUndoCleanupFixture();
  const backend = getHostFs();
  const originalCopy = backend.copyFileSync.bind(backend);
  try {
    seedReachableUndoPair(fixture);
    const reachableBefore = snapshotDirectoryNames(fixture);
    backend.copyFileSync = /* SAFETY: asserted as typeof backend.copyFileSync. */ (() => {
      throw new Error("injected before-snapshot copy failure");
    }) as typeof backend.copyFileSync;

    const handle = beginUndoCapture(fixture, "submit", [], "before-failure");

    assert.equal(handle.eligible, false, "the failed before-snapshot is ineligible");
    assert.deepEqual(snapshotDirectoryNames(fixture), reachableBefore);
  } finally {
    backend.copyFileSync = originalCopy;
    fs.rmSync(fixture.rootDir, { recursive: true, force: true });
  }
});

test("a failed after-snapshot preserves the pre-op reachable set", () => {
  const fixture = createUndoCleanupFixture();
  const backend = getHostFs();
  const originalCopy = backend.copyFileSync.bind(backend);
  try {
    seedReachableUndoPair(fixture);
    const reachableBefore = snapshotDirectoryNames(fixture);
    const handle = beginUndoCapture(fixture, "submit", [], "after-failure");
    backend.copyFileSync = /* SAFETY: asserted as typeof backend.copyFileSync. */ (() => {
      throw new Error("injected after-snapshot copy failure");
    }) as typeof backend.copyFileSync;

    const outcome = finishUndoCapture(fixture, "after-failure", "submit", [], "main", "error", handle);

    assert.equal(outcome.eligible, false, "the failed after-snapshot is not recorded");
    assert.deepEqual(snapshotDirectoryNames(fixture), reachableBefore);
  } finally {
    backend.copyFileSync = originalCopy;
    fs.rmSync(fixture.rootDir, { recursive: true, force: true });
  }
});
