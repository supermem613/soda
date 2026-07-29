import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { TestRepo } from "./harness.js";

describe("revert changelist stamping", () => {
  // updatedAt is the record of when a changelist last changed. Stamping it on
  // every changelist during a revert makes an untouched changelist look edited,
  // which misreports history to anyone reading pending state.
  it("stamps only the changelists it actually modified", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"], ["b.txt", "b1\n", "seed b"]] });
    try {
      const touched = await repo.newCl("touched");
      const untouched = await repo.newCl("untouched");

      repo.writeFile("a.txt", "a2\n");
      repo.writeFile("b.txt", "b2\n");
      const assignA = await repo.runSd(["assign", "-c", touched, "a.txt"]);
      assert.equal(assignA.status, 0, assignA.stderr || assignA.stdout);
      const assignB = await repo.runSd(["assign", "-c", untouched, "b.txt"]);
      assert.equal(assignB.status, 0, assignB.stderr || assignB.stdout);

      const before = repo.readPending().changelists;
      const untouchedBefore = before[untouched]?.updatedAt;
      const touchedBefore = before[touched]?.updatedAt;
      assert.ok(untouchedBefore, "the untouched changelist exists before the revert");
      assert.ok(touchedBefore, "the target changelist exists before the revert");

      const revert = await repo.runSd(["revert", "-c", touched, "a.txt"]);
      assert.equal(revert.status, 0, revert.stderr || revert.stdout);

      const after = repo.readPending().changelists;
      assert.equal(
        after[untouched]?.updatedAt,
        untouchedBefore,
        "a changelist the revert never touched keeps its updatedAt",
      );
      assert.equal(after[untouched]?.files.length, 1, "and keeps its file");
      assert.notEqual(
        after[touched]?.updatedAt,
        touchedBefore,
        "the changelist the revert emptied is stamped",
      );
    } finally {
      repo.destroy();
    }
  });
});
