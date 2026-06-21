// opened/status display of per-chunk ownership: a chunk-split file shows which
// worktree lines each changelist owns.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

describe("chunk-display / opened shows per-chunk line ranges", () => {
  it("annotates each CL's entry with the worktree lines it owns", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = r.newCl("cl-a");
      assert.equal(r.runSd(["chunk", "-c", a, "f.txt:2-2"]).status, 0); // B -> cl-a; D stays default

      const out = r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      // cl-a owns the line-2 chunk; default owns the line-4 chunk.
      assert.match(out.stdout, /change cl-a-1 \(text\) \[chunks 2\]/);
      assert.match(out.stdout, /default change \(text\) \[chunks 4\]/);
    } finally {
      r.destroy();
    }
  });

  it("status shows the owned line ranges per changelist", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = r.newCl("cl-a");
      assert.equal(r.runSd(["chunk", "-c", a, "f.txt:2-2"]).status, 0);
      const out = r.runSd(["status"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /\(cl-a-1\) \[chunks 2\]/);
      assert.match(out.stdout, /\(default\) \[chunks 4\]/);
    } finally {
      r.destroy();
    }
  });

  it("opened -p pretty shows the owned line ranges", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = r.newCl("cl-a");
      assert.equal(r.runSd(["chunk", "-c", a, "f.txt:2-2"]).status, 0);
      const out = r.runSd(["opened", "-p"]);
      assert.equal(out.status, 0, out.stderr);
      assert.match(out.stdout, /\[chunks 2\]/);
      assert.match(out.stdout, /\[chunks 4\]/);
    } finally {
      r.destroy();
    }
  });
});
