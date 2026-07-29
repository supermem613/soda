// Component scenarios for revert. These pin the SD semantics so we notice if
// revert ever silently regresses.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string; hint?: string } {
  return JSON.parse(res.stdout);
}

describe("revert / failure reporting", () => {
  it("reports ok:false and a non-zero exit when a path cannot be restored", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"], ["b.txt", "b\n", "second"]] });
    try {
      const deleteA = await r.open("delete", ["a.txt"]);
      assert.equal(deleteA.status, 0, deleteA.stderr);
      const deleteB = await r.open("delete", ["b.txt"]);
      assert.equal(deleteB.status, 0, deleteB.stderr);

      const pending = r.readPending();
      const pendingFile = Object.values(pending.changelists)
        .flatMap((cl) => cl.files)
        .find((file) => file.depotPath.endsWith("b.txt"));
      if (!pendingFile) {
        throw new Error("expected pending entry for b.txt");
      }
      pendingFile.haveRev = "0".repeat(40);
      r.writePendingRaw(JSON.stringify(pending, null, 2));

      const rev = await r.runSd(["revert", "-a"]);
      assert.equal(rev.status, 1, rev.stderr);
      const envelope = json(rev);
      assert.equal(envelope.ok, false);
      assert.match(envelope.error ?? "", /b\.txt/);
      assert.equal(r.readFile("a.txt"), "a\n");
    } finally {
      r.destroy();
    }
  });
});
