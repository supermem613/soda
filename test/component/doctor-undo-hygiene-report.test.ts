import { strict as assert } from "node:assert";
import { test } from "node:test";

import {
  readUndoHygieneBytes,
  seedUndoHygieneFixture,
} from "./doctor-undo-hygiene-report-fixture.js";
import { TestRepo } from "./harness.js";

interface DoctorRecord {
  name: string;
  orphanDirs?: number;
  pendingOrphanDirs?: number;
  staleTempFiles?: number;
  pendingTempFiles?: number;
}

test("sd doctor reports undo hygiene counts without deleting", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    assert.equal((await repo.runSd(["doctor", "fix"])).status, 0);
    const fixture = seedUndoHygieneFixture(repo);
    const before = readUndoHygieneBytes(fixture);

    const result = await repo.runSd(["doctor"]);
    const records = (/* SAFETY: asserted as { data: DoctorRecord[] }. */ JSON.parse(result.stdout) as { data: DoctorRecord[] }).data;
    const report = records.find((record) => record.name === "undo-hygiene");

    assert.ok(
      report,
      "no undo-hygiene record present in doctor results (scanUndoHygiene/checkUndoHygiene not wired)",
    );
    assert.equal(report.orphanDirs, 2);
    assert.equal(report.pendingOrphanDirs, 1);
    assert.equal(report.staleTempFiles, 2);
    assert.equal(report.pendingTempFiles, 0);
    assert.deepEqual(readUndoHygieneBytes(fixture), before);
  } finally {
    repo.destroy();
  }
});
