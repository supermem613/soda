import assert from "node:assert/strict";
import { existsSync } from "node:fs";
import { test } from "node:test";
import { comparePair, runDitl } from "./ditl.mjs";

const releaseSd = "C:\\Users\\marcusm\\repos\\soda-rs\\rust\\target\\release\\sd.exe";
const debugSd = "C:\\Users\\marcusm\\repos\\soda-rs\\rust\\target\\debug\\sd.exe";

test("unknown durable conflict diff blocks and is not treated as presentation", () => {
  const left = checkpoint("absent");
  const right = checkpoint("[{\"path\":\"conf.txt\"}]");
  const result = comparePair(left, right, []);
  assert.equal(result.blockers.length, 1);
  assert.equal(result.blockers[0].store, "conflicts");
  assert.equal(result.presentation.length, 0);
});

test("a frozen gap does not block the named store", () => {
  const left = checkpoint("absent");
  const right = checkpoint("[{\"path\":\"conf.txt\"}]");
  const result = comparePair(left, right, [
    { checkpoint: "edit-edit", store: "conflicts", rationale: "fixture gap" },
  ]);
  assert.equal(result.blockers.length, 0);
  assert.equal(result.expected.length, 1);
});

test("ditl captures happy-path and edit-edit against two explicit sd binaries", { timeout: 180000 }, async () => {
  assert.equal(existsSync(releaseSd), true);
  assert.equal(existsSync(debugSd), true);
  const report = await runDitl({ left: releaseSd, right: debugSd });
  assert.equal(report.gapsFrozen, true);
  assert.notEqual(report.executable.left, report.executable.right);
  assert.deepEqual(report.checkpoints.map((item) => item.id), ["happy-path", "edit-edit"]);
  const conflict = report.checkpoints[1];
  for (const lane of ["left", "right"]) {
    const stores = conflict.lanes[lane].stores;
    assert.equal(Object.hasOwn(stores, "conflicts"), true);
    assert.equal(Object.hasOwn(stores, "transaction"), true);
    assert.equal(Object.hasOwn(stores, "index"), true);
    assert.equal(Object.hasOwn(stores, "markers"), true);
    assert.notEqual(stores.conflicts, "absent");
    assert.notEqual(stores.transaction, "absent");
  }
  assert.equal(report.blockers.length, 0, JSON.stringify(report.blockers));
});

function checkpoint(conflicts) {
  return {
    id: "edit-edit",
    exitCode: 0,
    stores: {
      conflicts,
      transaction: "{\"origin\":\"stream-merge\"}",
      index: "conf.txt",
      markers: "<<<<<<<",
    },
  };
}
