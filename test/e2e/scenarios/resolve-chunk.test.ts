// Increment 5 — per-chunk resolution (`sd resolve <file> --chunk <id> --accept
// <ref>`). A file with two independent conflict regions can be resolved one
// region at a time, each toward a different side, by chunk id read from
// `sd conflicts --chunks`. The conflict stays open until every region is decided;
// then submit finalizes a 2-parent merge carrying the per-chunk choices.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface ChunkRecord {
  path?: string;
  chunk?: string;
  ordinal?: number;
  currentRef?: string;
  otherRef?: string;
  status?: string;
  accepted?: string;
}

async function chunks(r: TestRepo): Promise<ChunkRecord[]> {
  return (JSON.parse((await r.runSdRaw(["conflicts", "--chunks"])).stdout) as { data: ChunkRecord[] }).data;
}

describe("#per-chunk sd resolve --chunk", () => {
  it("resolves two conflict regions independently, each toward a different side, then finalizes", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "L1\nAAA\nL2\nBBB\nL3\n", "c2"]] });
    try {
      // feature-a changes both middle lines one way.
      await r.runSd(["stream", "feature-a"]);
      await r.open("edit", ["conf.txt"], { content: "L1\nA-a\nL2\nB-a\nL3\n" });
      assert.equal((await r.runSd(["submit", "-d", "a edit"])).status, 0);
      const tipA = r.runGit(["rev-parse", "refs/sd/streams/feature-a"]).stdout.trim();

      // feature-b changes both middle lines the other way.
      await r.runSd(["stream", "default"]);
      await r.runSd(["stream", "feature-b"]);
      await r.open("edit", ["conf.txt"], { content: "L1\nA-b\nL2\nB-b\nL3\n" });
      assert.equal((await r.runSd(["submit", "-d", "b edit"])).status, 0);
      const tipB = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();

      // Merge feature-a into feature-b -> two conflict regions.
      assert.equal((await r.runSdRaw(["merge", "feature-a"])).status, 0, "the merge records the overlaps");
      let recs = await chunks(r);
      assert.equal(recs.length, 2, "two conflict regions are reported");
      assert.ok(recs.every((c) => c.status === "unresolved"), "both start unresolved");
      const byOrdinal = [...recs].sort((a, b) => (a.ordinal ?? 0) - (b.ordinal ?? 0));
      const [first, second] = byOrdinal;
      // feature-b is the current stream; feature-a is the source.
      assert.equal(first.currentRef, "feature-b");
      assert.equal(first.otherRef, "feature-a");

      // Resolve the FIRST region toward feature-a (the source), the SECOND toward
      // feature-b (the current stream) — proving per-region independence.
      assert.equal(
        (await r.runSdRaw(["resolve", "conf.txt", "--chunk", first.chunk!, "--accept", "feature-a"])).status,
        0,
        "first region accepts feature-a",
      );

      // After one chunk: that region is resolved, the other is still a conflict,
      // and the worktree still has markers for the undecided region.
      recs = await chunks(r);
      assert.equal(recs.find((c) => c.chunk === first.chunk)?.status, "resolved", "first region resolved");
      assert.equal(recs.find((c) => c.chunk === second.chunk)?.status, "unresolved", "second region still open");
      const mid = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.match(mid, /A-a/, "the accepted first side is in the worktree");
      assert.ok(mid.includes("<<<<<<<"), "the undecided second region still shows markers");

      // submit is still blocked while one region is unresolved.
      assert.notEqual((await r.runSdRaw(["submit", "-d", "early"])).status, 0, "submit blocked until all regions decided");

      // Resolve the SECOND region toward feature-b.
      assert.equal(
        (await r.runSdRaw(["resolve", "conf.txt", "--chunk", second.chunk!, "--accept", "feature-b"])).status,
        0,
        "second region accepts feature-b",
      );

      // Now the conflict is fully cleared and the worktree holds the mixed result.
      assert.deepEqual(await chunks(r), [], "no conflict regions remain");
      assert.equal(
        fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"),
        "L1\nA-a\nL2\nB-b\nL3\n",
        "the worktree carries feature-a's first line and feature-b's second line",
      );

      // Finalize: a 2-parent merge commit carrying the per-chunk resolution.
      assert.equal((await r.runSdRaw(["submit", "-d", "merge feature-a"])).status, 0, "finalize succeeds");
      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.ok(parents.includes(tipA) && parents.includes(tipB), "2-parent merge of both tips");
      assert.equal(r.runGit(["show", `${newTip}:conf.txt`]).stdout, "L1\nA-a\nL2\nB-b\nL3\n", "the merge commit carries the per-chunk choices");
    } finally {
      r.destroy();
    }
  });
});
