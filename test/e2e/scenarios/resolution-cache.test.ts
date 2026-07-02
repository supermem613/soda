// Phase 3 increment 2 — the resolution cache (rerere, the moat). A conflict
// resolution is durable, content-addressed data keyed by tripleHash =
// sha256(base|ours|theirs). Once a triple is resolved, the SAME triple recurring
// on any later merge auto-applies the cached resolution: no marker is
// materialized, no conflict record is created, and submit finalizes straight
// through. The cache is content-addressed, so the recurrence does not need the
// same file path or the same streams — only the same three side bytes.
//
// This is the executable spec for the cache. It stays RED until recordMerge
// auto-applies a cached resolution and applyResolution writes one.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

/**
 * Round 1: teach the cache. feature-a and feature-b diverge conf.txt over the
 * common base "orig\n" (triple = orig|BBB|AAA), then a resolve --accept feature-a
 * records the resolution (-> AAA) into the content-addressed cache.
 */
async function teachCache(r: TestRepo): Promise<void> {
  await r.runSd(["stream", "feature-a"]);
  await r.open("edit", ["conf.txt"], { content: "AAA\n" });
  assert.equal((await r.runSd(["submit", "-d", "a edit"])).status, 0);

  await r.runSd(["stream", "default"]);
  await r.runSd(["stream", "feature-b"]);
  await r.open("edit", ["conf.txt"], { content: "BBB\n" });
  assert.equal((await r.runSd(["submit", "-d", "b edit"])).status, 0);

  assert.equal((await r.runSdRaw(["merge", "feature-a"])).status, 0, "round 1 merge records the overlap");
  assert.equal(
    (JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: unknown[] }).data.length,
    1,
    "round 1 has one conflict to resolve (the cache is empty)",
  );
  assert.equal((await r.runSdRaw(["resolve", "conf.txt", "--accept", "feature-a"])).status, 0, "round 1 resolve clears");
  assert.equal((await r.runSdRaw(["submit", "-d", "merge a"])).status, 0, "round 1 finalizes");
}

/**
 * Round 2: a fresh pair of streams whose conf2.txt forms the SAME content triple
 * (orig|BBB|AAA) on a DIFFERENT path. Leaves the worktree on feature-d. Returns
 * the two stream tips.
 */
async function forkRecurringPair(r: TestRepo): Promise<{ tipC: string; tipD: string }> {
  await r.runSd(["stream", "default"]);
  await r.runSd(["stream", "feature-c"]);
  await r.open("edit", ["conf2.txt"], { content: "AAA\n" });
  assert.equal((await r.runSd(["submit", "-d", "c edit"])).status, 0);
  const tipC = r.runGit(["rev-parse", "refs/sd/streams/feature-c"]).stdout.trim();

  await r.runSd(["stream", "default"]);
  await r.runSd(["stream", "feature-d"]);
  await r.open("edit", ["conf2.txt"], { content: "BBB\n" });
  assert.equal((await r.runSd(["submit", "-d", "d edit"])).status, 0);
  const tipD = r.runGit(["rev-parse", "refs/sd/streams/feature-d"]).stdout.trim();

  return { tipC, tipD };
}

describe("#moat resolution cache (rerere)", () => {
  it("auto-applies a cached resolution so a recurring identical conflict needs no resolve and finalizes", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"], ["conf2.txt", "orig\n", "c3"]],
    });
    try {
      await teachCache(r);
      const { tipC, tipD } = await forkRecurringPair(r);

      // Merge feature-c into feature-d: same triple -> cached resolution auto-applies.
      const merge = await r.runSdRaw(["merge", "feature-c"]);
      assert.equal(merge.status, 0, `round 2 merge must succeed: ${merge.stderr || merge.stdout}`);
      const mergeJson = JSON.stringify(JSON.parse(merge.stdout));
      assert.doesNotMatch(mergeJson, /conflicted/, "the recurring conflict is reported as merged, not conflicted");

      // THE MOAT: nothing left to resolve, and the worktree already holds the
      // cached resolution bytes with no markers.
      assert.deepEqual(
        (JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: unknown[] }).data,
        [],
        "a cached resolution leaves no conflict to resolve",
      );
      const merged = fs.readFileSync(path.join(r.cwd, "conf2.txt"), "utf8");
      assert.equal(merged, "AAA\n", "the cached resolution is auto-applied to the worktree");
      assert.equal((merged.match(/<{7}/g) ?? []).length, 0, "no conflict markers are materialized");

      // Submit finalizes straight through with no resolve step.
      const submit = await r.runSdRaw(["submit", "-d", "merge c"]);
      assert.equal(submit.status, 0, `finalize must succeed with no resolve step: ${submit.stderr || submit.stdout}`);
      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-d"]).stdout.trim();
      const parents = r
        .runGit(["rev-list", "--parents", "-n", "1", newTip])
        .stdout.trim()
        .split(/\s+/)
        .slice(1);
      assert.equal(parents.length, 2, "finalize builds a 2-parent merge commit");
      assert.ok(parents.includes(tipD) && parents.includes(tipC), "both tips are parents");
      assert.equal(
        r.runGit(["show", `${newTip}:conf2.txt`]).stdout,
        "AAA\n",
        "the merge commit carries the auto-applied cached resolution",
      );
    } finally {
      r.destroy();
    }
  });

  it("commits the cached resolution from the durable merge tree even if the worktree bytes are lost before finalize", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"], ["conf2.txt", "orig\n", "c3"]],
    });
    try {
      await teachCache(r);
      const { tipC, tipD } = await forkRecurringPair(r);

      // The merge auto-applies the cached resolution (conf2.txt -> AAA in the worktree).
      assert.equal((await r.runSdRaw(["merge", "feature-c"])).status, 0, "round 2 merge auto-resolves");
      assert.equal(fs.readFileSync(path.join(r.cwd, "conf2.txt"), "utf8"), "AAA\n", "auto-applied to the worktree");

      // Simulate a crash that interrupted the worktree flush: the auto-applied
      // bytes never reached disk and the file still holds the current side (BBB).
      // The resolution is baked into the DURABLE merge tree, so finalize must still
      // commit AAA, never the lost/stale worktree bytes.
      fs.writeFileSync(path.join(r.cwd, "conf2.txt"), "BBB\n");

      const submit = await r.runSdRaw(["submit", "-d", "merge c"]);
      assert.equal(submit.status, 0, `finalize must succeed: ${submit.stderr || submit.stdout}`);
      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-d"]).stdout.trim();
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.equal(parents.length, 2, "finalize builds a 2-parent merge commit");
      assert.ok(parents.includes(tipD) && parents.includes(tipC), "both tips are parents");
      assert.equal(
        r.runGit(["show", `${newTip}:conf2.txt`]).stdout,
        "AAA\n",
        "the merge commit carries the cached resolution from the durable tree, not the lost worktree bytes",
      );
    } finally {
      r.destroy();
    }
  });

  // POSIX only: exec bits are untracked on Windows, so the mode dimension of the
  // cache key cannot differ there.
  it("does not auto-apply a byte-identical resolution when the exec bit differs (POSIX)", { skip: skipAll || process.platform === "win32" }, async () => {
    const r = new TestRepo({
      seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"], ["conf2.txt", "orig\n", "c3"]],
    });
    try {
      // Teach the cache at mode 100644 (conf.txt sides are non-executable).
      await teachCache(r);

      // Round 2 forms the SAME byte triple on conf2.txt, but both sides are
      // EXECUTABLE (100755). The mode is part of the cache key, so this is a
      // distinct conflict identity and the 100644 resolution must NOT auto-apply.
      await r.runSd(["stream", "default"]);
      await r.runSd(["stream", "feature-c"]);
      await r.open("edit", ["conf2.txt"], { content: "AAA\n" });
      fs.chmodSync(path.join(r.cwd, "conf2.txt"), 0o755);
      assert.equal((await r.runSd(["submit", "-d", "c edit"])).status, 0);

      await r.runSd(["stream", "default"]);
      await r.runSd(["stream", "feature-d"]);
      await r.open("edit", ["conf2.txt"], { content: "BBB\n" });
      fs.chmodSync(path.join(r.cwd, "conf2.txt"), 0o755);
      assert.equal((await r.runSd(["submit", "-d", "d edit"])).status, 0);

      assert.equal((await r.runSdRaw(["merge", "feature-c"])).status, 0, "the merge is recorded");
      // A real, unresolved conflict is recorded — the exec-bit-different recurrence
      // is not silently auto-resolved by the 100644 cache entry.
      assert.equal(
        (JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: Array<{ path?: string }> }).data.filter(
          (c) => c.path === "conf2.txt",
        ).length,
        1,
        "a byte-identical but exec-bit-different conflict is not auto-resolved by the 100644 cache entry",
      );
      const markered = fs.readFileSync(path.join(r.cwd, "conf2.txt"), "utf8");
      assert.equal((markered.match(/<{7}/g) ?? []).length, 1, "the recurrence materializes real markers");
    } finally {
      r.destroy();
    }
  });
});
