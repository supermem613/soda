import { strict as assert } from "node:assert";
import { test } from "node:test";

import { reclaimUndoHygiene } from "../../src/journal/undo.js";
import { withUndoWriterLease } from "../../src/workspace/undoBarrier.js";
import {
  allExist,
  noneExist,
  seedUndoHygieneFixFixture,
} from "./doctor-undo-hygiene-fix-fixture.js";
import { TestRepo } from "./harness.js";

interface DoctorRecord {
  name: string;
  recordType?: string;
  fixStatus?: string;
  reclaimedBytes?: number;
  truncated?: boolean;
}

test("sd doctor --fix reclaims only grace-expired unreachable undo orphans", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    assert.equal((await repo.runSd(["doctor", "--fix"])).status, 0);
    const fixture = seedUndoHygieneFixFixture(repo);

    const result = await repo.runSd(["doctor", "--fix"]);
    const records = (JSON.parse(result.stdout) as { data: DoctorRecord[] }).data;
    const fix = records.find((record) => record.name === "undo-hygiene");

    assert.ok(fix, "no undo-hygiene fix record present");
    assert.equal(fix.recordType, "fix");
    assert.equal(fix.fixStatus, "fixed");
    assert.ok((fix.reclaimedBytes ?? 0) > 0, "reclaimed bytes are reported");
    assert.equal(fix.truncated, false);
    assert.equal(
      noneExist([...fixture.oldOrphanPaths, ...fixture.tempPaths]),
      true,
      "old orphan dirs still present after --fix (no destructive reclaim wired)",
    );
    assert.equal(allExist(fixture.reachablePaths), true, "reachable snapshot pairs are preserved");
    assert.equal(allExist([fixture.recentOrphanPath]), true, "in-grace orphan snapshots are preserved");
  } finally {
    repo.destroy();
  }
});

test("undo hygiene reclaim stops at scan caps without deleting partially measured objects", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    assert.equal((await repo.runSd(["doctor", "--fix"])).status, 0);
    const fixture = seedUndoHygieneFixFixture(repo);
    const result = reclaimUndoHygiene(repo.workspaceRepoDir(), {
      caps: { maxFiles: 1, maxBytes: 1024 * 1024, maxMs: 1_000 },
    });

    assert.equal(result.acquired, true);
    assert.equal(result.truncated, true);
    assert.equal(result.removedObjects, 0);
    assert.equal(
      allExist([...fixture.oldOrphanPaths, fixture.recentOrphanPath, ...fixture.reachablePaths, ...fixture.tempPaths]),
      true,
      "a capped pass preserves every object it could not fully revalidate",
    );
  } finally {
    repo.destroy();
  }
});

test("undo hygiene reclaim fails closed while the writer lease is held", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    assert.equal((await repo.runSd(["doctor", "--fix"])).status, 0);
    const fixture = seedUndoHygieneFixFixture(repo);
    const result = withUndoWriterLease(repo.workspaceRepoDir(), () => reclaimUndoHygiene(repo.workspaceRepoDir()));

    assert.equal(result.acquired, false);
    assert.equal(result.removedObjects, 0);
    assert.equal(allExist([...fixture.oldOrphanPaths, ...fixture.tempPaths]), true);
  } finally {
    repo.destroy();
  }
});
