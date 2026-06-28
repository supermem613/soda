// E2E spec for the vdiff 3-way merge surface (m3-vdiff-actions / m3-vdiff-ux).
//
// The merge/conflict BUSINESS LOGIC is complete; this proves the vdiff DATA +
// WRITE contract that any UX (browser/TUI/agent) drives:
//
//   buildMergeRecords(ctx) emits one kind:"merge" header per carried conflict
//   (ref-named sides, whole-file pane text, total/unresolved counts) plus one
//   kind:"mergeChunk" per conflict chunk; and handleVdiffAction routes
//   resolveTakeRef / resolveTakeChunk through the single applyResolution funnel,
//   so accepting a side in vdiff is byte-identical to `sd resolve --accept`.
//
// The conflict is a real stream<->origin/branch divergence so the records carry
// currentRef / otherRef identities (the ref names the panes are headed by and
// the accept selectors resolve by), exactly as a branch-divergence pull records.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";
import { buildContext } from "../../../src/context.js";
import { handleVdiffAction } from "../../../src/commands/vdiff.js";
import { buildMergeRecords } from "../../../src/vdiff/mergeRecords.js";
import type { VdiffRecord } from "../../../src/vdiff/html.js";

const skipAll = !distAvailable();

function gitIn(cwd: string, args: string[]): { status: number; stdout: string; stderr: string } {
  const r = spawnSync("git", args, {
    cwd,
    encoding: "utf8",
    env: {
      ...process.env,
      GIT_CONFIG_GLOBAL: path.join(cwd, ".gitconfig-none"),
      GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
    },
  });
  return { status: r.status ?? -1, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
}

/** Drive a TRUE stream<->origin/branch divergence on conf.txt's single line, so
 *  the recorded conflict carries currentRef (the stream) and otherRef
 *  (origin/shared) identities. */
async function makeDivergence(r: TestRepo, tmp: string): Promise<void> {
  const remote = path.join(tmp, "remote.git");
  assert.equal(gitIn(tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
  assert.equal(r.runGit(["remote", "add", "origin", remote]).status, 0);
  assert.equal(r.runGit(["push", "-q", "origin", "main"]).status, 0);

  await r.runSd(["stream", "feature-x"]);
  assert.equal((await r.runSd(["push", "shared"])).status, 0);

  await r.open("edit", ["conf.txt"], { content: "STREAM\n" });
  assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);

  const up = path.join(tmp, "up");
  assert.equal(gitIn(tmp, ["clone", "-q", remote, up]).status, 0);
  gitIn(up, ["config", "user.email", "u@t"]);
  gitIn(up, ["config", "user.name", "u"]);
  assert.equal(gitIn(up, ["checkout", "-q", "-b", "shared", "origin/shared"]).status, 0);
  fs.writeFileSync(path.join(up, "conf.txt"), "REMOTE\n");
  gitIn(up, ["add", "conf.txt"]);
  gitIn(up, ["commit", "-qm", "remote edit"]);
  assert.equal(gitIn(up, ["push", "-q", "origin", "shared"]).status, 0);

  assert.equal((await r.runSdRaw(["pull"])).status, 0);
}

function recordsOf(bundle: VdiffRecord[], kind: string): VdiffRecord[] {
  return bundle.filter((rec) => rec.kind === kind);
}

function str(rec: VdiffRecord, key: string): string {
  const value = rec[key];
  assert.equal(typeof value, "string", `record.${key} should be a string`);
  return value as string;
}

describe("vdiff / 3-way merge surface", () => {
  it("builds kind:merge + kind:mergeChunk records headed by side ref identities", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-merge-")));
    try {
      await makeDivergence(r, tmp);
      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });
      const bundle = buildMergeRecords(ctx);

      const merges = recordsOf(bundle, "merge").filter((m) => m.path === "conf.txt");
      assert.equal(merges.length, 1, "exactly one merge header for conf.txt");
      const header = merges[0];
      // Sides are named by REF identity, never positional ours/theirs.
      assert.ok(str(header, "currentRef").length > 0, "currentRef ref present");
      assert.ok(str(header, "otherRef").length > 0, "otherRef ref present");
      assert.notEqual(header.currentRef, header.otherRef, "the two sides are distinct refs");
      // Whole-file pane text for the base / current / other panes.
      assert.equal(header.current, "STREAM\n", "current pane = the stream side bytes");
      assert.equal(header.other, "REMOTE\n", "other pane = the origin/shared side bytes");
      assert.equal(header.total, 1, "one conflict chunk");
      assert.equal(header.unresolved, 1, "still unresolved");

      const chunks = recordsOf(bundle, "mergeChunk").filter((c) => c.path === "conf.txt");
      assert.equal(chunks.length, 1, "one mergeChunk record");
      const chunk = chunks[0];
      assert.ok(str(chunk, "chunk").length > 0, "chunk id present");
      assert.equal(chunk.status, "unresolved", "chunk starts unresolved");
      assert.equal(chunk.current, "STREAM\n", "chunk current side bytes");
      assert.equal(chunk.other, "REMOTE\n", "chunk other side bytes");
      // The accept selectors are the same identity refs the panes are headed by.
      assert.equal(chunk.currentRef, header.currentRef, "chunk carries the current ref selector");
      assert.equal(chunk.otherRef, header.otherRef, "chunk carries the other ref selector");
    } finally {
      r.destroy();
    }
  });

  it("resolveTakeChunk funnels through applyResolution: accepts the other side, clears the conflict", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-merge-")));
    try {
      await makeDivergence(r, tmp);
      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });
      const getBundle = (): VdiffRecord[] => buildMergeRecords(ctx);

      const chunk = recordsOf(getBundle(), "mergeChunk").find((c) => c.path === "conf.txt")!;
      const otherRef = str(chunk, "otherRef");

      const updated = await handleVdiffAction(
        ctx,
        { action: "resolveTakeChunk", path: "conf.txt", chunk: chunk.chunk, ref: otherRef },
        getBundle,
      );

      // The single conflict chunk decided => the conflict record clears entirely.
      assert.equal(recordsOf(updated, "merge").filter((m) => m.path === "conf.txt").length, 0, "merge header gone after the only chunk is decided");
      // applyResolution wrote the accepted (other) side verbatim; no markers.
      const worktree = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.equal(worktree, "REMOTE\n", "worktree holds the accepted other-side bytes");
      assert.equal((await r.runSdRaw(["conflicts"])).stdout.includes("conf.txt"), false, "no carried conflict remains");
    } finally {
      r.destroy();
    }
  });

  it("resolveTakeRef funnels through applyResolution: accepts the current side whole-file", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-merge-")));
    try {
      await makeDivergence(r, tmp);
      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });
      const getBundle = (): VdiffRecord[] => buildMergeRecords(ctx);

      const header = recordsOf(getBundle(), "merge").find((m) => m.path === "conf.txt")!;
      const currentRef = str(header, "currentRef");

      const updated = await handleVdiffAction(
        ctx,
        { action: "resolveTakeRef", path: "conf.txt", ref: currentRef },
        getBundle,
      );

      assert.equal(recordsOf(updated, "merge").filter((m) => m.path === "conf.txt").length, 0, "merge header gone after whole-file accept");
      assert.equal(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), "STREAM\n", "worktree holds the accepted current-side bytes");
    } finally {
      r.destroy();
    }
  });
});
