import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { collectUnrestoredPaths } from "../../src/workspace/shelfSaveVerify.js";
import type { PendingState } from "../../src/domain/types.js";

describe("shelf save worktree restoration verifier", () => {
  it("flags a path whose worktree still holds the pre-revert bytes and clears it once restored", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      const opened = await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      assert.equal(opened.status, 0, opened.stderr);

      // Snapshot pending while the worktree still holds the shelved bytes. This
      // is the exact state a half-transformed save would leave: the change is
      // recorded but the working file is NOT at its have-rev.
      const snap = r.readPending() as unknown as PendingState;
      assert.deepEqual(
        collectUnrestoredPaths(snap, src, r.cwd),
        ["a.txt"],
        "verifier must report a path whose worktree bytes differ from have-rev",
      );

      // Restore the change; the working tree returns to have-rev.
      const reverted = await r.runSd(["revert", "-a", "-c", src]);
      assert.equal(reverted.status, 0, reverted.stderr);
      assert.equal(r.readFile("a.txt"), "base\n");
      assert.deepEqual(
        collectUnrestoredPaths(snap, src, r.cwd),
        [],
        "verifier must report a clean tree once every path sits at have-rev",
      );
    } finally {
      r.destroy();
    }
  });
});
