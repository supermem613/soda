// E2E for `sd chunk`: assign changed lines of a file to a changelist so one
// dirty file can be submitted across several changelists.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

function parseEnvelope(stdout: string): { data: Array<Record<string, unknown>>; error?: string; hint?: string } {
  return JSON.parse(stdout) as { data: Array<Record<string, unknown>>; error?: string; hint?: string };
}

describe("chunk / split one file across changelists", () => {
  it("submits only the assigned chunk, leaving the rest for default", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      // Two independent changes: line 2 (->B) and line 4 (->D).
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const cl = await r.newCl("fix");

      // Assign only line 2's chunk to the named changelist.
      const assign = await r.runSd(["chunk", "-c", cl, "f.txt:2-2"]);
      assert.equal(assign.status, 0, assign.stderr);
      const assigned = parseEnvelope(assign.stdout).data[0];
      assert.equal(assigned.path, "f.txt");
      assert.equal(assigned.cl, cl);
      assert.equal(assigned.chunkCount, 1);

      // Submitting the named CL commits HEAD + only line 2's change.
      const subFix = await r.runSd(["submit", "-c", cl]);
      assert.equal(subFix.status, 0, subFix.stderr);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\nB\n3\n4\n5\n");

      // Line 4's change is still pending in default and submits on its own.
      const subDef = await r.runSd(["submit"]);
      assert.equal(subDef.status, 0, subDef.stderr);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\nB\n3\nD\n5\n");
    } finally {
      r.destroy();
    }
  });

  it("packs only the assigned chunk's bytes for the named CL", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const cl = await r.newCl("fix");
      assert.equal((await r.runSd(["chunk", "-c", cl, "f.txt:2-2"])).status, 0);

      // Apply the packed CL into a fresh clone of the original and confirm the
      // worktree shows ONLY line 2's change, proving the changed facet was the
      // reconstructed chunk blob and not the whole dirty file.
      const dpk = r.abs("fix.dpk");
      assert.equal((await r.runSd(["pack", cl, "-o", dpk])).status, 0);

      const dst = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
      try {
        const applied = await dst.runSd(["apply", dpk]);
        assert.equal(applied.status, 0, applied.stderr);
        assert.equal(dst.readFile("f.txt"), "1\nB\n3\n4\n5\n");
      } finally {
        dst.destroy();
      }
    } finally {
      r.destroy();
    }
  });
});

describe("chunk / guards", () => {
  it("refuses a range with no changed lines", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\n");
      const cl = await r.newCl("fix");
      const out = await r.runSd(["chunk", "-c", cl, "f.txt:3-3"]);
      assert.notEqual(out.status, 0);
      assert.equal(out.stderr, "");
      assert.match(parseEnvelope(out.stdout).error!, /no changed lines/i);
    } finally {
      r.destroy();
    }
  });

  it("refuses assigning chunks to the default changelist", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\n");
      await r.runSd(["opened"]);
      const out = await r.runSd(["chunk", "-c", "default", "f.txt:2-2"]);
      assert.notEqual(out.status, 0);
      assert.equal(out.stderr, "");
      assert.match(parseEnvelope(out.stdout).error!, /default/i);
    } finally {
      r.destroy();
    }
  });
});
