// E2E scenarios for `sd chunks` — the structured per-chunk ownership read that
// pairs with the `sd chunk` write. This is the GET twin the visual diff layer
// consumes: each change chunk of an opened text file, with its worktree line
// range and current owning changelist.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface ChunkRecord {
  path: string;
  index: number;
  worktreeStart: number;
  worktreeLines: number;
  headStart: number;
  headLines: number;
  cl: string;
}

async function chunksOf(r: TestRepo, args: string[] = []): Promise<ChunkRecord[]> {
  const out = await r.runSdRaw(["chunks", ...args]);
  assert.equal(out.status, 0, out.stderr);
  const payload = JSON.parse(out.stdout) as { command: string; data: ChunkRecord[] };
  assert.equal(payload.command, "chunks");
  return payload.data;
}

describe("chunks / structured read", () => {
  it("reports each change chunk with its worktree range and owning CL", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "a\nb\nc\nd\ne\n", "c1"]] });
    try {
      // Two separated change chunks: line 2 (b->B) and line 4 (d->D), with an
      // unchanged line 3 between so soda keeps them distinct.
      await r.open("edit", ["f.txt"], { content: "a\nB\nc\nD\ne\n" });

      const before = (await chunksOf(r)).filter((c) => c.path === "f.txt");
      assert.equal(before.length, 2, "two distinct change chunks");
      assert.deepEqual(
        before.map((c) => [c.worktreeStart, c.worktreeLines]),
        [[2, 1], [4, 1]],
        "chunk worktree ranges",
      );
      assert.ok(before.every((c) => c.cl === "default"), "unassigned chunks belong to default");

      // Assign only the second chunk (worktree line 4) to a named CL.
      const cl = await r.newCl("side");
      const assign = await r.runSd(["chunk", "-c", cl, "f.txt:4-4"]);
      assert.equal(assign.status, 0, assign.stderr);

      const after = (await chunksOf(r)).filter((c) => c.path === "f.txt");
      assert.equal(after.length, 2);
      const first = after.find((c) => c.worktreeStart === 2)!;
      const second = after.find((c) => c.worktreeStart === 4)!;
      assert.equal(first.cl, "default", "untouched chunk stays in default");
      assert.equal(second.cl, cl, "assigned chunk reports the named CL");
    } finally {
      r.destroy();
    }
  });

  it("round-trips: a reported chunk range feeds straight back into sd chunk", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["f.txt", "a\nb\nc\nd\ne\n", "c1"]] });
    try {
      await r.open("edit", ["f.txt"], { content: "a\nB\nc\nD\ne\n" });
      const cl = await r.newCl("side");

      const chunk = (await chunksOf(r)).filter((c) => c.path === "f.txt")[0];
      const a = chunk.worktreeStart;
      const b = chunk.worktreeStart + Math.max(chunk.worktreeLines, 1) - 1;
      const assign = await r.runSd(["chunk", "-c", cl, `f.txt:${a}-${b}`]);
      assert.equal(assign.status, 0, assign.stderr);

      const owner = (await chunksOf(r)).find((c) => c.path === "f.txt" && c.worktreeStart === a)!;
      assert.equal(owner.cl, cl, "the range read from sd chunks assigns the intended chunk");
    } finally {
      r.destroy();
    }
  });

  it("filters to a single file when given a path", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["f.txt", "a\nb\n", "c1"],
        ["g.txt", "x\ny\n", "c2"],
      ],
    });
    try {
      await r.open("edit", ["f.txt"], { content: "a\nB\n" });
      await r.open("edit", ["g.txt"], { content: "X\ny\n" });

      const onlyF = await chunksOf(r, ["f.txt"]);
      assert.ok(onlyF.length > 0, "f.txt has chunks");
      assert.ok(onlyF.every((c) => c.path === "f.txt"), "no g.txt chunks when filtered to f.txt");
    } finally {
      r.destroy();
    }
  });

  it("lists chunks across all opened text files when unfiltered", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["f.txt", "a\nb\n", "c1"],
        ["g.txt", "x\ny\n", "c2"],
      ],
    });
    try {
      await r.open("edit", ["f.txt"], { content: "A\nb\n" });
      await r.open("edit", ["g.txt"], { content: "x\nY\n" });

      const all = await chunksOf(r);
      const paths = new Set(all.map((c) => c.path));
      assert.ok(paths.has("f.txt"), "f.txt present");
      assert.ok(paths.has("g.txt"), "g.txt present");
    } finally {
      r.destroy();
    }
  });
});
