// Merge lifecycle (Phase 3): `sd merge --abort` backs out of an in-flight merge,
// restoring the pre-merge worktree and dropping the transaction + conflict
// records so the user is never trapped. `sd merge --continue` finalizes the merge
// exactly like `sd submit` does. Both are the executable spec; they stay RED
// until the lifecycle flags are built.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

/** Two local streams diverging on conf.txt (feature-a=AAA, feature-b=BBB),
 *  worktree left on feature-b. Returns the two tips. */
function divergentStreams(r: TestRepo): { tipA: string; tipB: string } {
  r.runSd(["stream", "feature-a"]);
  r.open("edit", ["conf.txt"], { content: "AAA\n" });
  assert.equal(r.runSd(["submit", "-d", "a edit"]).status, 0);
  const tipA = r.runGit(["rev-parse", "refs/sd/streams/feature-a"]).stdout.trim();
  r.runSd(["stream", "default"]);
  r.runSd(["stream", "feature-b"]);
  r.open("edit", ["conf.txt"], { content: "BBB\n" });
  assert.equal(r.runSd(["submit", "-d", "b edit"]).status, 0);
  const tipB = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();
  return { tipA, tipB };
}

describe("sd merge lifecycle — --abort / --continue", () => {
  it("--abort restores the pre-merge worktree, clears the conflict + transaction, and moves no stream", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      const { tipA, tipB } = divergentStreams(r);
      assert.equal(r.runSdRaw(["merge", "feature-a"]).status, 0, "the merge is recorded");
      assert.match(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), /<{7}/, "markers present before abort");

      const abort = r.runSdRaw(["merge", "--abort"]);
      assert.equal(abort.status, 0, `--abort must succeed: ${abort.stderr || abort.stdout}`);

      // The conflict record and the transaction are gone.
      assert.deepEqual(
        (JSON.parse(r.runSdRaw(["conflicts"]).stdout) as { data: unknown[] }).data,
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
      assert.equal(r.runSdRaw(["stream", "default"]).status, 0, "the merge gate is released after abort");
    } finally {
      r.destroy();
    }
  });

  it("--abort with no merge in progress is a clear error", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["conf.txt", "orig\n", "c1"]] });
    try {
      r.runSd(["stream", "feature-x"]);
      const abort = r.runSdRaw(["merge", "--abort"]);
      assert.notEqual(abort.status, 0, "abort without a merge must fail");
      assert.match(JSON.parse(abort.stdout).error, /no merge|not in progress|in progress/i, "explains there is nothing to abort");
    } finally {
      r.destroy();
    }
  });

  it("--continue finalizes the resolved merge as a 2-parent commit, like submit", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      const { tipA, tipB } = divergentStreams(r);
      assert.equal(r.runSdRaw(["merge", "feature-a"]).status, 0, "the merge is recorded");
      assert.equal(r.runSdRaw(["resolve", "conf.txt", "--accept", "feature-a"]).status, 0, "resolve the conflict");

      const cont = r.runSdRaw(["merge", "--continue"]);
      assert.equal(cont.status, 0, `--continue must finalize: ${cont.stderr || cont.stdout}`);

      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.equal(parents.length, 2, "--continue builds a 2-parent merge commit");
      assert.ok(parents.includes(tipB) && parents.includes(tipA), "both tips are parents");
      assert.equal(r.runGit(["show", `${newTip}:conf.txt`]).stdout, "AAA\n", "the resolved side is committed");
      // The transaction is gone.
      assert.deepEqual(
        (JSON.parse(r.runSdRaw(["conflicts"]).stdout) as { data: unknown[] }).data,
        [],
        "no records remain after continue",
      );
    } finally {
      r.destroy();
    }
  });

  it("--continue refuses while conflicts remain unresolved", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      divergentStreams(r);
      assert.equal(r.runSdRaw(["merge", "feature-a"]).status, 0, "the merge is recorded");
      const cont = r.runSdRaw(["merge", "--continue"]);
      assert.notEqual(cont.status, 0, "--continue refuses unresolved conflicts");
      assert.match(JSON.parse(cont.stdout).error, /conflict|unresolved|resolve/i, "explains the conflict gate");
    } finally {
      r.destroy();
    }
  });

  it("rejects conflicting modes (a stream plus --abort/--continue)", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["conf.txt", "orig\n", "c1"]] });
    try {
      r.runSd(["stream", "feature-x"]);
      const both = r.runSdRaw(["merge", "feature-y", "--abort"]);
      assert.notEqual(both.status, 0, "a stream arg with --abort is rejected");
      assert.match(JSON.parse(both.stdout).error, /exactly one|abort|continue/i, "explains the mutual exclusion");
    } finally {
      r.destroy();
    }
  });

  it("--continue on a vanished transaction errors and never submits unrelated pending work", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"], ["other.txt", "x\n", "c3"]] });
    try {
      divergentStreams(r);
      assert.equal(r.runSdRaw(["merge", "feature-a"]).status, 0, "the merge is recorded");
      assert.equal(r.runSdRaw(["resolve", "conf.txt", "--accept", "feature-a"]).status, 0, "resolve the conflict");

      const tipBefore = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();

      // Simulate a concurrent finalize/abort deleting the transaction out from
      // under --continue.
      fs.rmSync(path.join(r.workspaceWorktreeDir(), "merge-transaction.json"), { force: true });

      const cont = r.runSdRaw(["merge", "--continue"]);
      assert.notEqual(cont.status, 0, "--continue on a vanished transaction must error");
      assert.match(JSON.parse(cont.stdout).error, /no merge|already finalized|in progress/i, "clear error, not a normal submit");

      // The stream tip did not advance: no stray commit was made.
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim(),
        tipBefore,
        "--continue made no commit when the transaction was gone",
      );
    } finally {
      r.destroy();
    }
  });
});
