// Stale chunk-ownership cleanup: assignments must be pruned when a file leaves
// a changelist (submit, revert, change -d) so they can never mis-bind a future
// identical change.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("chunk-cleanup / submit prunes the submitted CL's assignments", () => {
  it("does not let a stale assignment claim a later identical change", { skip: skipAll }, async () => {
    // Two lines share the content "2". Change the first to B and assign it to
    // cl-a, then submit cl-a.
    const r = new TestRepo({ seed: [["f.txt", "x\n2\n3\n2\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "x\nB\n3\n2\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      assert.equal((await r.runSd(["submit", "-c", a])).status, 0);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "x\nB\n3\n2\n5\n");

      // Now introduce the SAME 2->B change on line 4. With cl-a's assignment
      // pruned at submit, this belongs to default and must commit.
      r.writeFile("f.txt", "x\nB\n3\nB\n5\n");
      assert.equal((await r.runSd(["submit"])).status, 0);
      assert.equal(
        r.runGit(["show", "HEAD:f.txt"]).stdout,
        "x\nB\n3\nB\n5\n",
        "default must own and commit the new line-4 change, not a stale cl-a assignment",
      );
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-cleanup / revert prunes assignments", () => {
  it("revert -a clears chunk ownership so re-edits go to default", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "x\n2\n3\n2\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "x\nB\n3\n2\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      assert.equal((await r.runSd(["revert", "-a"])).status, 0);
      r.runGit(["checkout", "--", "f.txt"]);

      // Re-introduce the same 2->B change on a DIFFERENT line. With cl-a's
      // assignment cleared by revert, default owns it and commits it.
      r.writeFile("f.txt", "x\n2\n3\nB\n5\n");
      assert.equal((await r.runSd(["submit"])).status, 0);
      assert.equal(
        r.runGit(["show", "HEAD:f.txt"]).stdout,
        "x\n2\n3\nB\n5\n",
        "default must own the re-introduced change after revert -a cleared cl-a",
      );
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-cleanup / change -d clears assignments", () => {
  it("deleting a changelist removes its chunk assignments", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      // Release cl-a's file, then delete the changelist.
      assert.equal((await r.runSd(["revert", "-c", a, "f.txt"])).status, 0);
      assert.equal((await r.runSd(["change", "-d", a])).status, 0);

      // The line-2 change now belongs to default again; submitting default
      // commits it.
      assert.equal((await r.runSd(["submit"])).status, 0);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\n2\n3\nD\n5\n",
        "after reverting cl-a, line 2 is back to HEAD and default owns line 4");
    } finally {
      r.destroy();
    }
  });
});
