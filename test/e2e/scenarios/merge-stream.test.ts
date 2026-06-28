// Gap #1 — local stream merge (`sd merge <stream>`): combine one local stream
// into the current one without a remote round-trip. It rides the same engine as
// the #2 stream<->remote-branch divergence: a true overlap records a structured
// conflict plus a durable MergeTransaction, submit is blocked until resolved, and
// finalize builds a correct 2-parent merge commit (parents = current tip + the
// merged source tip), never a 1-parent commit that drops the source.
//
// This is the executable spec for #1. It stays RED until `sd merge <stream>` is
// built on the shared merge recorder + finalize.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

/**
 * Build two local streams that diverge on the same line over a common base:
 * feature-a sets conf.txt to AAA, feature-b sets it to BBB, both forked from
 * main. Leaves the worktree on feature-b. Returns the two stream tips.
 */
async function divergentStreams(r: TestRepo): Promise<{ tipA: string; tipB: string }> {
  await r.runSd(["stream", "feature-a"]);
  await r.open("edit", ["conf.txt"], { content: "AAA\n" });
  assert.equal((await r.runSd(["submit", "-d", "a edit"])).status, 0);
  const tipA = r.runGit(["rev-parse", "refs/sd/streams/feature-a"]).stdout.trim();

  // Back to the common base, then fork the second stream and diverge on the
  // same line.
  await r.runSd(["stream", "default"]);
  await r.runSd(["stream", "feature-b"]);
  await r.open("edit", ["conf.txt"], { content: "BBB\n" });
  assert.equal((await r.runSd(["submit", "-d", "b edit"])).status, 0);
  const tipB = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();

  return { tipA, tipB };
}

describe("#1 sd merge <stream> — local stream merge", () => {
  it("records a conflict + transaction, leaves the source unchanged, blocks submit, and finalizes a 2-parent merge", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-merge-stream-")));
    try {
      const { tipA, tipB } = await divergentStreams(r);
      // The worktree is on feature-b; merge feature-a into it.

      const merge = await r.runSdRaw(["merge", "feature-a"]);
      assert.equal(merge.status, 0, `sd merge must record the overlap, not fail: ${merge.stderr || merge.stdout}`);
      const mergeJson = JSON.stringify(JSON.parse(merge.stdout));
      assert.match(mergeJson, /conflicted/, "the merge reports the overlap as conflicted");
      assert.match(mergeJson, /conf\.txt/, "the conflicted path is named");

      // Exactly one carried conflict.
      const conflicts = JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: Array<{ path?: string }> };
      assert.equal(conflicts.data.filter((c) => c.path === "conf.txt").length, 1, "one conflict recorded");
      assert.equal(conflicts.data.length, 1, "no spurious conflicts");

      // Single-level markers with both sides.
      const markered = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.equal((markered.match(/<{7}/g) ?? []).length, 1, "single-level markers");
      assert.match(markered, /AAA/, "the source (feature-a) side is preserved");
      assert.match(markered, /BBB/, "the current (feature-b) side is preserved");

      // The SOURCE stream is untouched by the merge.
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-a"]).stdout.trim(),
        tipA,
        "merging feature-a does not move feature-a",
      );
      // The current stream tip is not advanced until finalize (recoverable).
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim(),
        tipB,
        "the current stream tip is unchanged until the merge is finalized",
      );

      // Submit is blocked while unresolved.
      const blocked = await r.runSdRaw(["submit", "-d", "premature"]);
      assert.notEqual(blocked.status, 0, "submit refuses while the merge conflict is unresolved");
      assert.match(JSON.parse(blocked.stdout).error, /conflict|unresolved|resolve/i, "submit explains the gate");

      // Resolve by ref: accept the source side.
      const resolved = await r.runSdRaw(["resolve", "conf.txt", "--accept", "feature-a"]);
      assert.equal(resolved.status, 0, `resolve --accept <source> must clear: ${resolved.stderr || resolved.stdout}`);
      assert.equal(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), "AAA\n", "accept feature-a writes its bytes");

      // Finalize: a correct 2-parent merge commit on the current stream.
      const submit = await r.runSdRaw(["submit", "-d", "merge feature-a"]);
      assert.equal(submit.status, 0, `finalize must succeed: ${submit.stderr || submit.stdout}`);
      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();
      const parents = r
        .runGit(["rev-list", "--parents", "-n", "1", newTip])
        .stdout.trim()
        .split(/\s+/)
        .slice(1);
      assert.equal(parents.length, 2, "finalize builds a 2-parent merge commit");
      assert.ok(parents.includes(tipB), "the current stream tip is a parent");
      assert.ok(parents.includes(tipA), "the merged source stream tip is the second parent");
      assert.equal(r.runGit(["show", `${newTip}:conf.txt`]).stdout, "AAA\n", "the merge carries the resolved side");

      // The source stream is STILL untouched after finalize.
      assert.equal(
        r.runGit(["rev-parse", "refs/sd/streams/feature-a"]).stdout.trim(),
        tipA,
        "finalize does not move the source stream",
      );
    } finally {
      r.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("records a clean (disjoint) merge with no conflicts and finalizes a 2-parent commit", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"], ["other.txt", "x\n", "c3"]],
    });
    try {
      // feature-a changes conf.txt; feature-b changes a DISJOINT file.
      await r.runSd(["stream", "feature-a"]);
      await r.open("edit", ["conf.txt"], { content: "AAA\n" });
      assert.equal((await r.runSd(["submit", "-d", "a edit"])).status, 0);
      const tipA = r.runGit(["rev-parse", "refs/sd/streams/feature-a"]).stdout.trim();

      await r.runSd(["stream", "default"]);
      await r.runSd(["stream", "feature-b"]);
      await r.open("edit", ["other.txt"], { content: "BBB\n" });
      assert.equal((await r.runSd(["submit", "-d", "b edit"])).status, 0);
      const tipB = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();

      const merge = await r.runSdRaw(["merge", "feature-a"]);
      assert.equal(merge.status, 0, merge.stderr || merge.stdout);
      const mergeJson = JSON.stringify(JSON.parse(merge.stdout));
      assert.doesNotMatch(mergeJson, /conflicted/, "a disjoint merge has no conflicts");
      assert.deepEqual(
        (JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: unknown[] }).data,
        [],
        "no conflict records for a clean merge",
      );

      // Both sides are present in the worktree, no markers.
      assert.equal(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), "AAA\n", "incoming change applied");
      assert.equal(fs.readFileSync(path.join(r.cwd, "other.txt"), "utf8"), "BBB\n", "current change kept");

      // Submit finalizes the clean merge as a 2-parent commit with both changes.
      assert.equal((await r.runSdRaw(["submit", "-d", "merge feature-a"])).status, 0);
      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.equal(parents.length, 2, "clean merge still finalizes a 2-parent commit");
      assert.ok(parents.includes(tipB) && parents.includes(tipA), "both tips are parents");
      assert.equal(r.runGit(["show", `${newTip}:conf.txt`]).stdout, "AAA\n", "merge carries the incoming change");
      assert.equal(r.runGit(["show", `${newTip}:other.txt`]).stdout, "BBB\n", "merge carries the current change");
    } finally {
      r.destroy();
    }
  });

  it("refuses to switch streams while a merge transaction is open", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await divergentStreams(r);
      assert.equal((await r.runSdRaw(["merge", "feature-a"])).status, 0, "the merge is recorded");

      // Switching away from the merge's stream is fenced until it is finalized.
      const toDefault = await r.runSdRaw(["stream", "default"]);
      assert.notEqual(toDefault.status, 0, "cannot switch to default mid-merge");
      assert.match(JSON.parse(toDefault.stdout).error, /merge|finalize|progress/i, "switch explains the merge gate");

      const toOther = await r.runSdRaw(["stream", "feature-a"]);
      assert.notEqual(toOther.status, 0, "cannot switch to another stream mid-merge");

      // `sd switch <branch>` is fenced too, so it cannot bypass the merge anchor.
      const switchBranch = await r.runSdRaw(["switch", "-c", "sidebar"]);
      assert.notEqual(switchBranch.status, 0, "cannot switch branches mid-merge");
      assert.match(JSON.parse(switchBranch.stdout).error, /merge|finalize|progress/i, "switch explains the merge gate");

      // After resolving and finalizing, switching works again.
      assert.equal((await r.runSdRaw(["resolve", "conf.txt", "--accept", "feature-a"])).status, 0);
      assert.equal((await r.runSdRaw(["submit", "-d", "merge"])).status, 0);
      assert.equal((await r.runSdRaw(["stream", "default"])).status, 0, "switching is allowed once the merge is finalized");
    } finally {
      r.destroy();
    }
  });

  it("preserves new work the user opens on a clean merged path before finalize", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"], ["other.txt", "x\n", "c3"]],
    });
    try {
      // Clean disjoint merge: feature-a touches conf.txt, feature-b touches other.txt.
      await r.runSd(["stream", "feature-a"]);
      await r.open("edit", ["conf.txt"], { content: "AAA\n" });
      assert.equal((await r.runSd(["submit", "-d", "a edit"])).status, 0);
      await r.runSd(["stream", "default"]);
      await r.runSd(["stream", "feature-b"]);
      await r.open("edit", ["other.txt"], { content: "BBB\n" });
      assert.equal((await r.runSd(["submit", "-d", "b edit"])).status, 0);

      assert.equal((await r.runSdRaw(["merge", "feature-a"])).status, 0, "clean merge recorded");

      // The user opens NEW work on conf.txt (a clean merged path) before finalize.
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "USER-WORK\n");

      assert.equal((await r.runSdRaw(["submit", "-d", "merge feature-a"])).status, 0, "finalize succeeds");
      const newTip = r.runGit(["rev-parse", "refs/sd/streams/feature-b"]).stdout.trim();

      // The merge commit carries the merged baseline (the unstaged edit is not
      // folded in, matching git's index model) ...
      assert.equal(r.runGit(["show", `${newTip}:conf.txt`]).stdout, "AAA\n", "merge commit has the merged baseline");
      // ... but the user's work is NOT lost: it survives in the worktree ...
      assert.equal(
        fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"),
        "USER-WORK\n",
        "the user's new work survives in the worktree",
      );
      // ... and stays opened in pending (not silently pruned by the merge).
      const opened = JSON.parse((await r.runSdRaw(["opened"])).stdout) as { data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> } };
      assert.ok(
        opened.data.changelists.flatMap((c) => c.files).some((f) => f.path === "conf.txt"),
        "the re-opened clean path stays opened after finalize",
      );
    } finally {
      r.destroy();
    }
  });

  // POSIX only: an exec-bit-only reopen is invisible on Windows.
  it("keeps a clean merged path opened when the user reopens it with an exec-bit-only change (POSIX)", { skip: skipAll || process.platform === "win32" }, async () => {
    const r = new TestRepo({
      seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"], ["other.txt", "x\n", "c3"]],
    });
    try {
      await r.runSd(["stream", "feature-a"]);
      await r.open("edit", ["conf.txt"], { content: "AAA\n" });
      assert.equal((await r.runSd(["submit", "-d", "a edit"])).status, 0);
      await r.runSd(["stream", "default"]);
      await r.runSd(["stream", "feature-b"]);
      await r.open("edit", ["other.txt"], { content: "BBB\n" });
      assert.equal((await r.runSd(["submit", "-d", "b edit"])).status, 0);

      assert.equal((await r.runSdRaw(["merge", "feature-a"])).status, 0, "clean merge recorded");

      // Reopen the clean merged path with ONLY a mode change (content unchanged).
      fs.chmodSync(path.join(r.cwd, "conf.txt"), 0o755);

      assert.equal((await r.runSdRaw(["submit", "-d", "merge feature-a"])).status, 0, "finalize succeeds");

      // The mode-only change is new work, so the path is not pruned as consumed.
      const opened = JSON.parse((await r.runSdRaw(["opened"])).stdout) as { data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> } };
      assert.ok(
        opened.data.changelists.flatMap((c) => c.files).some((f) => f.path === "conf.txt"),
        "an exec-bit-only reopen keeps the path opened after finalize",
      );
    } finally {
      r.destroy();
    }
  });
});
