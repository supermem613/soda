// lookupBlobsAtBatch memoizes resolved `<commit>:<path>` lookups so overlapping
// callers in one invocation share a single `cat-file --batch-check` spawn. The
// memo is only sound because a concrete commit's tree is immutable, so these
// pin both halves of that invariant: a concrete object id is reused, and a
// symbolic ref is always re-resolved.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { TestRepo } from "./harness.js";
import { lookupBlobsAtBatch } from "../../src/git/plumbing.js";
import { createPerfSink, runWithPerf } from "../../src/platform/perf.js";

function gitSpawns(recorder: { toJSON(): { phases: Array<{ name: string }> } }): number {
  return recorder.toJSON().phases.filter((p) => p.name.startsWith("git:")).length;
}

describe("lookupBlobsAtBatch memo", () => {
  it("resolves a concrete commit's blob once and serves the repeat without another git spawn", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "seed"]] });
    try {
      const headSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const expected = r.runGit(["rev-parse", "HEAD:a.txt"]).stdout.trim();

      const first = createPerfSink({ enabled: true })!;
      const firstResult = runWithPerf(first, () => lookupBlobsAtBatch(headSha, ["a.txt"], r.cwd));
      assert.equal(firstResult.get("a.txt"), expected);
      assert.equal(gitSpawns(first), 1, "the first lookup must actually ask git");

      const second = createPerfSink({ enabled: true })!;
      const secondResult = runWithPerf(second, () => lookupBlobsAtBatch(headSha, ["a.txt"], r.cwd));
      assert.equal(secondResult.get("a.txt"), expected, "the memoized answer must match the resolved one");
      assert.equal(gitSpawns(second), 0, "the repeat lookup must be served from the memo");
    } finally {
      r.destroy();
    }
  });

  it("re-resolves a symbolic ref after HEAD moves", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "seed"]] });
    try {
      const before = lookupBlobsAtBatch("HEAD", ["a.txt"], r.cwd).get("a.txt");
      assert.equal(before, r.runGit(["rev-parse", "HEAD:a.txt"]).stdout.trim());

      r.externalCommit("a.txt", "v2\n", "advance");

      const after = lookupBlobsAtBatch("HEAD", ["a.txt"], r.cwd).get("a.txt");
      const expectedAfter = r.runGit(["rev-parse", "HEAD:a.txt"]).stdout.trim();
      assert.equal(after, expectedAfter, "a symbolic ref must follow HEAD to its new tree");
      assert.notEqual(after, before, "HEAD moved, so the resolved blob must change");
    } finally {
      r.destroy();
    }
  });

  it("keeps per-repo answers separate for the same path", async () => {
    const a = new TestRepo({ seed: [["a.txt", "repo-a\n", "seed"]] });
    const b = new TestRepo({ seed: [["a.txt", "repo-b\n", "seed"]] });
    try {
      const aHead = a.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const bHead = b.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const aBlob = lookupBlobsAtBatch(aHead, ["a.txt"], a.cwd).get("a.txt");
      const bBlob = lookupBlobsAtBatch(bHead, ["a.txt"], b.cwd).get("a.txt");

      assert.equal(aBlob, a.runGit(["rev-parse", "HEAD:a.txt"]).stdout.trim());
      assert.equal(bBlob, b.runGit(["rev-parse", "HEAD:a.txt"]).stdout.trim());
      assert.notEqual(aBlob, bBlob, "different content must resolve to different blobs");
    } finally {
      a.destroy();
      b.destroy();
    }
  });

  it("reports null for a path absent from the commit and still answers present paths", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "seed"]] });
    try {
      const headSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const result = lookupBlobsAtBatch(headSha, ["a.txt", "missing.txt"], r.cwd);
      assert.equal(result.get("a.txt"), r.runGit(["rev-parse", "HEAD:a.txt"]).stdout.trim());
      assert.equal(result.get("missing.txt"), null);

      // The absent answer is memoized too, and must stay absent on the repeat.
      const repeat = lookupBlobsAtBatch(headSha, ["missing.txt"], r.cwd);
      assert.equal(repeat.get("missing.txt"), null);
    } finally {
      r.destroy();
    }
  });
});
