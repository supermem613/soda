// Remaining chunk gaps: unassign back to default, pure-deletion chunks, and a
// loud warning when an assignment no longer matches any change.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("chunk-extra / unassign a chunk back to default", () => {
  it("sd chunk -d returns the chunk to default", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\n4\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      const un = await r.runSd(["chunk", "-d", "f.txt:2-2"]);
      assert.equal(un.status, 0, un.stderr);

      // Default owns the chunk again; submitting default commits it.
      assert.equal((await r.runSd(["submit"])).status, 0);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\nB\n3\n4\n5\n");
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-extra / pure-deletion chunk", () => {
  it("assigns and submits a deletion-only chunk", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\n2\n4\n5\n"); // deleted line 3
      const a = await r.newCl("cl-a");
      // The deletion sits at the line now holding "4" (worktree line 3).
      const assign = await r.runSd(["chunk", "-c", a, "f.txt:3-3"]);
      assert.equal(assign.status, 0, assign.stderr);

      assert.equal((await r.runSd(["submit", "-c", a])).status, 0);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\n2\n4\n5\n");
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-extra / fail loud on unresolvable assignment", () => {
  it("warns when an assigned chunk no longer matches any change", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\n4\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      // Change the same line to different content; the assignment's signature
      // no longer matches.
      r.writeFile("f.txt", "1\nC\n3\n4\n5\n");
      const out = await r.runSd(["opened"]);
      assert.match(out.stderr, /chunk assignment.*no longer match/i);
    } finally {
      r.destroy();
    }
  });
});
