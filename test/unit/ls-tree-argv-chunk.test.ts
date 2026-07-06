import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { chunkPathspecsByArgvBudget } from "../../src/git/plumbing.js";

// Batched `git ls-tree -r -z <ref> -- <paths>` places every pathspec on argv.
// Windows caps a spawned command line near 32767 bytes, so a very large submit
// would overflow it in a single call. chunkPathspecsByArgvBudget splits the
// path list into batches that each stay within a byte budget while preserving
// every path, so the caller runs one bounded ls-tree per batch and merges.
describe("chunkPathspecsByArgvBudget", () => {
  it("keeps every path in one chunk when the total is within budget", () => {
    const paths = ["a.txt", "b.txt", "c.txt"];
    const chunks = chunkPathspecsByArgvBudget(paths, 1000);
    assert.equal(chunks.length, 1);
    assert.deepEqual(chunks[0], paths);
  });

  it("splits into budget-bounded chunks that preserve every path in order", () => {
    const paths: string[] = [];
    for (let i = 0; i < 50; i += 1) {
      paths.push(`dir/subdir/file-${i}.txt`);
    }
    const budget = 100;
    const chunks = chunkPathspecsByArgvBudget(paths, budget);
    assert.ok(chunks.length > 1, `expected multiple chunks, got ${chunks.length}`);
    for (const chunk of chunks) {
      const bytes = chunk.reduce((sum, p) => sum + Buffer.byteLength(p, "utf8") + 1, 0);
      assert.ok(bytes <= budget, `chunk exceeded budget: ${bytes} > ${budget}`);
    }
    assert.deepEqual(chunks.flat(), paths);
  });

  it("gives a single over-budget path its own chunk rather than dropping it", () => {
    const longPath = "x".repeat(500);
    const chunks = chunkPathspecsByArgvBudget(["short.txt", longPath, "next.txt"], 50);
    assert.deepEqual(chunks.flat(), ["short.txt", longPath, "next.txt"]);
    const soloChunk = chunks.find((c) => c.includes(longPath));
    assert.ok(soloChunk, "expected a chunk containing the long path");
    assert.deepEqual(soloChunk, [longPath]);
  });

  it("returns no chunks for an empty path list", () => {
    assert.deepEqual(chunkPathspecsByArgvBudget([], 100), []);
  });
});
