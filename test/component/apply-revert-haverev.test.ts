// MemoryPal scenario: apply then revert restores edit+delete without poison.
// Real-git object-model residual stays on the thin contract card.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { TestRepo } from "./harness.js";
import { changeArchivePath } from "../support/archivePath.js";

describe("sd apply/revert have-rev restore under MemoryPal", () => {
  it("restores both an edited and a deleted file after sd apply", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1-head-content\n", "init"], ["gone.txt", "v1-head-content\n", "init gone"]] });
    try {
      assert.equal((await r.open("edit", ["a.txt"], { content: "v2-edited\n" })).status, 0);
      assert.equal((await r.open("delete", ["gone.txt"])).status, 0);

      const dpk = changeArchivePath(r);
      const pk = await r.runSd(["pack", "default", "-o", dpk]);
      assert.equal(pk.status, 0, pk.stderr || pk.stdout);

      const rv = await r.runSd(["revert", "-a"]);
      assert.equal(rv.status, 0, rv.stderr || rv.stdout);
      assert.equal(r.readFile("a.txt"), "v1-head-content\n");
      assert.ok(r.exists("gone.txt"));

      const ap = await r.runSd(["apply", dpk]);
      assert.equal(ap.status, 0, ap.stderr || ap.stdout);
      const cl = JSON.parse(ap.stdout).data[0].cl as string;
      assert.ok(typeof cl === "string" && cl.length > 0);
      assert.ok(!r.exists("gone.txt"));

      const rv2 = await r.runSd(["revert", "-c", cl, "-a"]);
      assert.equal(rv2.status, 0, rv2.stderr || rv2.stdout);

      const restoredEdit = r.readFile("a.txt");
      assert.ok(!restoredEdit.startsWith("tree "), "revert must not write commit-object text");
      assert.equal(restoredEdit, "v1-head-content\n");
      assert.ok(r.exists("gone.txt"));
      const restoredDelete = r.readFile("gone.txt");
      assert.ok(!restoredDelete.startsWith("tree "));
      assert.equal(restoredDelete, "v1-head-content\n");
    } finally {
      r.destroy();
    }
  });
});
