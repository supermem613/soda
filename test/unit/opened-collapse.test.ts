import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import {
  OPENED_COLLAPSE_THRESHOLD,
  createOpenedCollapse,
  type OpenedCollapseEntry,
} from "../../src/commands/openedCollapse.js";

function entry(rel: string): OpenedCollapseEntry {
  return { rel, dirKey: "" };
}

describe("opened collapse", () => {
  it("collapses 10,000 files under one child directory into one summary and a bounded buffer", () => {
    // 10k is the old heap-floor high mark. Collapse must fire long before that
    // (threshold 1024) so peak retained entries stay at the threshold, not N.
    const n = 10_000;
    const collapse = createOpenedCollapse();
    for (let i = 0; i < n; i += 1) {
      collapse.consider(entry(`untracked/file-${i}.txt`));
    }
    const snap = collapse.snapshot();
    assert.equal(snap.visibleCount, n);
    assert.deepEqual(snap.collapsedDirs, [{ dir: "untracked", count: n }]);
    assert.equal(snap.buffered.length, 0);
  });

  it("lists every file in a child directory until the collapse threshold", () => {
    const collapse = createOpenedCollapse();
    for (let i = 0; i < OPENED_COLLAPSE_THRESHOLD; i += 1) {
      collapse.consider(entry(`untracked/file-${i}.txt`));
    }
    const snap = collapse.snapshot();
    assert.equal(snap.visibleCount, OPENED_COLLAPSE_THRESHOLD);
    assert.equal(snap.buffered.length, OPENED_COLLAPSE_THRESHOLD);
    assert.deepEqual(snap.collapsedDirs, []);
  });
});
