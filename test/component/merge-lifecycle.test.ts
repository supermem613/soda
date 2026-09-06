// Merge lifecycle: `sd merge abort` backs out of an in-flight merge,
// restoring the pre-merge worktree and dropping the transaction + conflict
// records so the user is never trapped. `sd merge continue` finalizes the merge
// exactly like `sd submit` does. Both are covered by this executable spec.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { buildContext } from "../../src/context.js";
import { abortMerge } from "../../src/commands/merge.js";
import { writeMergeTransactionDirect } from "../../src/workspace/mergeTransaction.js";
import { createPerfSink, runWithPerf } from "../../src/platform/perf.js";

/** Two local streams diverging on conf.txt (feature-a=AAA, feature-b=BBB),
 *  worktree left on feature-b. Returns the two tips. */
async function divergentStreams(r: TestRepo): Promise<{ tipA: string; tipB: string }> {
  await r.runSd(["stream", "create", "feature-a"]);
  await r.open("edit", ["conf.txt"], { content: "AAA\n" });
  assert.equal((await r.runSd(["submit", "-d", "a edit"])).status, 0);
  const tipA = r.runGit(["rev-parse", "refs/sd/streams/feature-a"]).stdout.trim();
  await r.runSd(["stream", "switch", "default"]);
  await r.runSd(["stream", "create", "feature-b"]);
  await r.open("edit", ["conf.txt"], { content: "BBB\n" });
  assert.equal((await r.runSd(["submit", "-d", "b edit"])).status, 0);
  const tipB = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();
  return { tipA, tipB };
}

describe("sd merge lifecycle — abort / continue", () => {
  it("clears a stale clean transaction without computing the merge union and records perf phases", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["next.txt", "L2\n", "c2"]] });
    try {
      assert.equal((await r.runSd(["opened"])).status, 0);
      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });
      const currentCommit = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const parent = r.runGit(["rev-parse", "HEAD^"]).stdout.trim();
      const currentTree = r.runGit(["rev-parse", "HEAD^{tree}"]).stdout.trim();
      writeMergeTransactionDirect(ctx.workspaceDir, ctx.wtName, {
        version: 2,
        id: "stale-clean",
        origin: "sync-step",
        currentCommit,
        incomingCommit: parent,
        base: parent,
        partialTree: currentTree,
        conflictPaths: [],
        targetRef: "refs/heads/main",
        createdAt: new Date().toISOString(),
      });

      const perf = createPerfSink({ enabled: true });
      assert.ok(perf);
      const result = await runWithPerf(perf, () => abortMerge(ctx, "abort"));
      assert.equal(result.records[0]?.fields.find((field) => field.tag === "status")?.value, "aborted");
      const report = perf.toJSON();
      assert.ok(report.events.some((event) => event.name === "abort:fast-path"));
      assert.ok(report.phases.some((phase) => phase.name === "abort:preflight"));
      assert.ok(report.phases.some((phase) => phase.name === "abort:clear-state"));
      assert.ok(report.phases.some((phase) => phase.name === "abort:pending-cleanup"));
      assert.ok(!report.phases.some((phase) => phase.name === "abort:compute-union"));
      assert.ok(!fs.existsSync(path.join(r.workspaceWorktreeDir(), "merge-transaction.json")));
    } finally {
      r.destroy();
    }
  });

  it("abort restores the pre-merge worktree, clears the conflict + transaction, and moves no stream", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      const { tipA, tipB } = await divergentStreams(r);
      assert.equal((await r.runSdRaw(["merge", "feature-a"])).status, 0, "the merge is recorded");
      assert.match(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), /<{7}/, "markers present before abort");

      const abort = await r.runSdRaw(["merge", "abort"]);
      assert.equal(abort.status, 0, `abort must succeed: ${abort.stderr || abort.stdout}`);

      // The conflict record and the transaction are gone.
      assert.deepEqual(
        (/* SAFETY: asserted as { data: unknown[] }. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: unknown[] }).data,
        [],
        "abort clears the conflict records",
      );
      // The worktree is restored to the current side (feature-b's content), no markers.
      assert.equal(
        fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"),
        "BBB\n",
        "abort restores the current stream's content",
      );
      // Neither stream moved.
      assert.equal(r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim(), tipB, "current stream unmoved");
      assert.equal(r.runGit(["rev-parse", "refs/sd/streams/feature-a"]).stdout.trim(), tipA, "source stream unmoved");

      // The merge gate is released: switching streams works again.
      assert.equal((await r.runSdRaw(["stream", "switch", "default"])).status, 0, "the merge gate is released after abort");
    } finally {
      r.destroy();
    }
  });

  it("abort with no merge in progress is a clear error", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "orig\n", "c1"]] });
    try {
      await r.runSd(["stream", "create", "feature-x"]);
      const abort = await r.runSdRaw(["merge", "abort"]);
      assert.notEqual(abort.status, 0, "abort without a merge must fail");
      assert.match(JSON.parse(abort.stdout).error, /no merge|not in progress|in progress/i, "explains there is nothing to abort");
    } finally {
      r.destroy();
    }
  });

  it("continue finalizes the resolved merge as a 2-parent commit, like submit", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      const { tipA, tipB } = await divergentStreams(r);
      assert.equal((await r.runSdRaw(["merge", "feature-a"])).status, 0, "the merge is recorded");
      assert.equal((await r.runSdRaw(["resolve", "conf.txt", "-a", "feature-a"])).status, 0, "resolve the conflict");

      const cont = await r.runSdRaw(["merge", "continue"]);
      assert.equal(cont.status, 0, `continue must finalize: ${cont.stderr || cont.stdout}`);

      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.equal(parents.length, 2, "continue builds a 2-parent merge commit");
      assert.ok(parents.includes(tipB) && parents.includes(tipA), "both tips are parents");
      assert.equal(r.runGit(["show", `${newTip}:conf.txt`]).stdout, "AAA\n", "the resolved side is committed");
      // The transaction is gone.
      assert.deepEqual(
        (/* SAFETY: asserted as { data: unknown[] }. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: unknown[] }).data,
        [],
        "no records remain after continue",
      );
    } finally {
      r.destroy();
    }
  });

  it("continue refuses while conflicts remain unresolved", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await divergentStreams(r);
      assert.equal((await r.runSdRaw(["merge", "feature-a"])).status, 0, "the merge is recorded");
      const cont = await r.runSdRaw(["merge", "continue"]);
      assert.notEqual(cont.status, 0, "continue refuses unresolved conflicts");
      assert.match(JSON.parse(cont.stdout).error, /conflict|unresolved|resolve/i, "explains the conflict gate");
    } finally {
      r.destroy();
    }
  });

  it("rejects conflicting modes (a stream plus abort/continue)", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "orig\n", "c1"]] });
    try {
      await r.runSd(["stream", "create", "feature-x"]);
      const both = await r.runSdRaw(["merge", "feature-y", "abort"]);
      assert.notEqual(both.status, 0, "a stream arg with abort is rejected");
      assert.match(JSON.parse(both.stdout).error, /exactly one|argument|mode|abort|continue/i, "explains the mutual exclusion");
    } finally {
      r.destroy();
    }
  });

  it("continue on a vanished transaction errors and never submits unrelated pending work", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"], ["other.txt", "x\n", "c3"]] });
    try {
      await divergentStreams(r);
      assert.equal((await r.runSdRaw(["merge", "feature-a"])).status, 0, "the merge is recorded");
      assert.equal((await r.runSdRaw(["resolve", "conf.txt", "-a", "feature-a"])).status, 0, "resolve the conflict");

      const tipBefore = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();

      // Simulate a concurrent finalize/abort deleting the transaction out from
      // under continue.
      fs.rmSync(path.join(r.workspaceWorktreeDir(), "merge-transaction.json"), { force: true });

      const cont = await r.runSdRaw(["merge", "continue"]);
      assert.notEqual(cont.status, 0, "continue on a vanished transaction must error");
      assert.match(JSON.parse(cont.stdout).error, /no merge|already finalized|in progress/i, "clear error, not a normal submit");

      // The stream tip did not advance: no stray commit was made.
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim(),
        tipBefore,
        "continue made no commit when the transaction was gone",
      );
    } finally {
      r.destroy();
    }
  });
});
