import { strict as assert } from "node:assert";
import { test } from "node:test";

import { scanUndoHygiene } from "../../src/journal/undo.js";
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
  reclaimableBytes?: number;
  truncated?: boolean;
}

test("sd doctor reports undo hygiene counts without deleting", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    assert.equal((await repo.runSd(["doctor", "--fix"])).status, 0);
    const fixture = seedUndoHygieneFixture(repo);
    const before = readUndoHygieneBytes(fixture);

    const result = await repo.runSd(["doctor"]);
    const records = (JSON.parse(result.stdout) as { data: DoctorRecord[] }).data;
    const report = records.find((record) => record.name === "undo-hygiene");

    assert.ok(
      report,
      "no undo-hygiene record present in doctor results (scanUndoHygiene/checkUndoHygiene not wired)",
    );
    assert.equal(report.orphanDirs, 2);
    assert.equal(report.pendingOrphanDirs, 1);
    assert.equal(report.staleTempFiles, 2);
    assert.equal(report.pendingTempFiles, 0);
    assert.ok((report.reclaimableBytes ?? 0) > 0);
    assert.equal(report.truncated, false);
    assert.deepEqual(readUndoHygieneBytes(fixture), before);
    assert.equal(
      scanUndoHygiene(repo.workspaceRepoDir(), { caps: { maxFiles: 1, maxBytes: 1_000, maxMs: 1_000 } }).truncated,
      true,
    );
  } finally {
    repo.destroy();
  }
});
