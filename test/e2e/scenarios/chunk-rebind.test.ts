// Cross-HEAD durable rebind: submitting an earlier chunk that shifts line
// numbers must not orphan a later chunk's assignment.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("chunk-rebind / line-shift survival", () => {
  it("keeps a later chunk owned after an earlier insertion chunk is submitted", { skip: skipAll }, async () => {
    // HEAD: 1..5. Worktree inserts INS after line 2 (cl-a) and changes 4->D
    // (cl-b). Worktree: 1,2,INS,3,D,5.
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\n2\nINS\n3\nD\n5\n");
      const a = await r.newCl("cl-a");
      const b = await r.newCl("cl-b");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:3-3"])).status, 0); // INS -> cl-a
      assert.equal((await r.runSd(["chunk", "-c", b, "f.txt:5-5"])).status, 0); // D   -> cl-b

      // Submit cl-a first: HEAD gains INS, shifting cl-b's chunk down a line.
      assert.equal((await r.runSd(["submit", "-c", a])).status, 0);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\n2\nINS\n3\n4\n5\n");

      // cl-b's anchor is now stale by position, but its chunk content (D) is
      // unchanged. Submitting cl-b must still commit D, not orphan it.
      assert.equal((await r.runSd(["submit", "-c", b])).status, 0);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\n2\nINS\n3\nD\n5\n");
    } finally {
      r.destroy();
    }
  });
});
