// Heal guard: already-open edit/haveRev=0 with path absent from HEAD must
// revert like an add. Shelf restore now prevents this pair, but older pending
// state still carries it (KB .github/scripts/run-checks.py).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

describe("revert / poisoned edit absent HEAD", () => {
  it("removes a poisoned edit/haveRev=0 when the path is absent from HEAD", async () => {
    const r = new TestRepo({ seed: [["keep.txt", "keep\n", "seed"]] });
    try {
      const opened = await r.open("add", ["ghost.txt"], { content: "poison\n" });
      assert.equal(opened.status, 0, opened.stderr);

      const pending = r.readPending();
      const entry = Object.values(pending.changelists)
        .flatMap((cl) => cl.files)
        .find((file) => file.depotPath.endsWith("ghost.txt"));
      if (!entry) {
        throw new Error("expected pending entry for ghost.txt");
      }
      entry.action = "edit";
      entry.haveRev = "0";
      r.writePendingRaw(JSON.stringify(pending, null, 2));

      const rev = await r.runSd(["revert", "ghost.txt"]);
      assert.equal(rev.status, 0, `revert failed: ${rev.stdout}\n${rev.stderr}`);
      assert.equal(r.exists("ghost.txt"), false, "revert must unlink the workspace file");

      const after = /* SAFETY: asserted as { data: { files: Array<{ path: string }> }; }. */ JSON.parse((await r.runSd(["status"])).stdout) as {
        data: { files: Array<{ path: string }> };
      };
      assert.equal(
        after.data.files.some((f) => f.path === "ghost.txt"),
        false,
        "revert must clear the poisoned path from pending state",
      );
    } finally {
      r.destroy();
    }
  });
});
