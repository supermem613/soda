// Durable carry recovery (case 2): a reconcile that crashed after writing the
// conflicts.json record but before flushing the worktree markers leaves the
// file at the rebased base (`theirs`) with the durable record intact. `sd pull`
// and `sd resolve` must re-materialize the markers from the record so the
// carried edit (`ours`) is never dropped and never silently resolved-to-base.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { buildContext } from "../../src/context.js";
import { handleVdiffAction } from "../../src/commands/vdiff.js";
import { writeUnsubmitTransaction } from "../../src/workspace/unsubmitTransaction.js";

/** Produce a real edit/edit carried conflict on conf.txt and stay on the stream. */
async function makeConflict(r: TestRepo): Promise<void> {
  await r.runSd(["stream", "create", "feature-x"]);
  await r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
  assert.equal((await r.runSd(["submit", "-d", "stream edit"])).status, 0);
  await r.runSd(["stream", "switch", "default"]);
  await r.open("edit", ["conf.txt"], { content: "BASE-CHANGED\n" });
  assert.equal((await r.runSd(["submit", "-d", "main edit"])).status, 0);
  await r.runSd(["stream", "switch", "feature-x"]);
  fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING\n");
  assert.equal((await r.runSdRaw(["pull"])).status, 0);
}

interface ConflictRecord {
  path: string;
  theirs: string | null;
  base?: string | null;
  ours?: string | null;
  materialized?: string;
}

/**
 * Simulate a case-1 crash: a pull captured the carry into the durable journal,
 * cleaned + rebased, but died BEFORE writing the conflict record. We reconstruct
 * that state from a completed conflict: write the journal from the record's
 * base/ours, then drop the record and set the worktree to the rebased base.
 */
function simulateUnrecordedCarry(r: TestRepo, p: string): void {
  const cjPath = path.join(r.workspaceWorktreeDir(), "conflicts.json");
  const rec = (/* SAFETY: asserted as { conflicts: ConflictRecord[] }. */ JSON.parse(fs.readFileSync(cjPath, "utf8")) as { conflicts: ConflictRecord[] }).conflicts.find(
    (c) => c.path === p,
  )!;
  fs.writeFileSync(
    path.join(r.workspaceWorktreeDir(), "carry-journal.json"),
    JSON.stringify({
      version: 1,
      files: [{ repoRel: p, cls: ["default"], action: "edit", base: rec.base, ours: rec.ours }],
    }),
  );
  // Crash before the record: no record, worktree at the rebased base.
  fs.writeFileSync(cjPath, JSON.stringify({ version: 3, conflicts: [] }));
  fs.writeFileSync(path.join(r.cwd, p), Buffer.from(rec.theirs!, "base64"));
}

/** Simulate a crash after the record but before the markers: file == theirs and
 * the record's viewFlushed is false (markers never flushed). */
function dropMarkersToTheirs(r: TestRepo, p: string): void {
  const cj = path.join(r.workspaceWorktreeDir(), "conflicts.json");
  const state = /* SAFETY: asserted as { version: number; conflicts: Array<ConflictRecord & { viewFlushed?: boolean }>; }. */ JSON.parse(fs.readFileSync(cj, "utf8")) as {
    version: number;
    conflicts: Array<ConflictRecord & { viewFlushed?: boolean }>;
  };
  const rec = state.conflicts.find((c) => c.path === p);
  assert.ok(rec, `${p} has a conflict record`);
  assert.ok(rec!.theirs !== null, "theirs side present");
  fs.writeFileSync(path.join(r.cwd, p), Buffer.from(rec!.theirs!, "base64"));
  assert.ok(!fs.readFileSync(path.join(r.cwd, p), "utf8").includes("<<<<<<<"), "markers gone");
  rec!.viewFlushed = false;
  fs.writeFileSync(cj, JSON.stringify(state));
}

describe("durable carry recovery re-materializes the conflict view", () => {
  it("sd pull -n preserves and sd pull restores the markers from the record after an interrupted reconcile", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      dropMarkersToTheirs(r, "conf.txt");
      const before = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");

      assert.equal((await r.runSdRaw(["pull", "-n"])).status, 0);
      assert.equal(
        fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"),
        before,
        "preview must not re-materialize markers",
      );

      assert.equal((await r.runSdRaw(["pull"])).status, 0);
      const live = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.ok(live.includes("<<<<<<<"), "pull re-materialized the conflict markers");
      assert.ok(live.includes("PENDING"), "the carried edit (ours) is back in the markers");
    } finally {
      r.destroy();
    }
  });

  it("sd resolve re-materializes and refuses instead of silently accepting the base", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      dropMarkersToTheirs(r, "conf.txt");

      const res = await r.runSdRaw(["resolve", "conf.txt"]);
      assert.notEqual(res.status, 0, "resolve must not silently clear an interrupted conflict");
      // The record must survive and the markers be restored.
      const conflicts = /* SAFETY: asserted as { data: unknown[] }. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: unknown[] };
      assert.notEqual(conflicts.data.length, 0, "the conflict record is preserved");
      assert.ok(
        fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8").includes("<<<<<<<"),
        "resolve re-materialized the markers",
      );
    } finally {
      r.destroy();
    }
  });

  it("does not re-materialize a genuine resolution that differs from the base", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      // The user reconciles to content that is NOT the base: a real resolution.
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "RESOLVED\n");

      const res = await r.runSdRaw(["resolve", "conf.txt"]);
      assert.equal(res.status, 0, res.stderr);
      const conflicts = /* SAFETY: asserted as { data: unknown[] }. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: unknown[] };
      assert.deepEqual(conflicts.data, [], "a genuine resolution clears normally, no false heal");
      assert.equal(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), "RESOLVED\n", "resolution kept");
    } finally {
      r.destroy();
    }
  });

  it("lets the user accept the base verbatim on a completed conflict without a heal loop", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r); // viewFlushed:true after a completed pull
      // The user resolves by accepting the incoming base bytes verbatim.
      const cj = path.join(r.workspaceWorktreeDir(), "conflicts.json");
      const rec = (/* SAFETY: asserted as { conflicts: ConflictRecord[] }. */ JSON.parse(fs.readFileSync(cj, "utf8")) as { conflicts: ConflictRecord[] }).conflicts.find(
        (c) => c.path === "conf.txt",
      )!;
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), Buffer.from(rec.theirs!, "base64"));

      const res = await r.runSdRaw(["resolve", "conf.txt"]);
      assert.equal(res.status, 0, "accepting the base on a flushed conflict resolves, no re-materialize loop");
      const conflicts = /* SAFETY: asserted as { data: unknown[] }. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: unknown[] };
      assert.deepEqual(conflicts.data, [], "the conflict is cleared");
      assert.ok(
        !fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8").includes("<<<<<<<"),
        "no markers were re-materialized",
      );
    } finally {
      r.destroy();
    }
  });

});

describe("durable carry journal recovery (case 1)", () => {
  it("sd pull recovers the carried edit from the journal when no record was written", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      simulateUnrecordedCarry(r, "conf.txt");
      // Pre-recovery: no conflict is recorded (the crash lost it from disk).
      assert.deepEqual((/* SAFETY: asserted as { data: unknown[] }. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: unknown[] }).data, []);

      const refused = await r.runSdRaw(["submit", "-d", "should refuse"]);
      assert.notEqual(refused.status, 0, "submit must refuse while the carry journal is present");
      assert.match(JSON.parse(refused.stdout).error, /interrupted|pull|recover/i);

      assert.equal((await r.runSdRaw(["pull"])).status, 0);

      const live = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.ok(live.includes("<<<<<<<"), "pull re-applied the carried edit as a conflict");
      assert.ok(live.includes("PENDING"), "the carried edit (ours) is recovered, not the base");
      assert.equal(
        fs.existsSync(path.join(r.workspaceWorktreeDir(), "carry-journal.json")),
        false,
        "the journal is cleared after recovery",
      );
      const conflicts = /* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse((await r.runSdRaw(["conflicts"])).stdout) as { data: Array<{ path?: string }> };
      assert.ok(conflicts.data.some((c) => c.path === "conf.txt"), "the conflict record is restored");
    } finally {
      r.destroy();
    }
  });

  it("re-opens a clean-restored default-CL carry after recovery so it is not stranded", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "orig\n", "c1"]] });
    try {
      // Bootstrap the workspace, then plant a pre-record crash journal for a
      // default-CL edit the upstream never touched (no conflict on re-apply).
      await r.open("edit", ["conf.txt"], { content: "bootstrap\n" });
      await r.runSd(["revert", "conf.txt"]);
      r.runGit(["checkout", "--", "conf.txt"]);
      fs.writeFileSync(
        path.join(r.workspaceWorktreeDir(), "carry-journal.json"),
        JSON.stringify({
          version: 1,
          files: [
            {
              repoRel: "conf.txt",
              cls: ["default"],
              action: "edit",
              base: Buffer.from("orig\n").toString("base64"),
              ours: Buffer.from("PENDING\n").toString("base64"),
            },
          ],
        }),
      );
      // The crash cleaned the worktree before the rebase: file sits at HEAD.
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "orig\n");

      assert.equal((await r.runSdRaw(["pull"])).status, 0);

      assert.equal(
        fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"),
        "PENDING\n",
        "the carried edit is restored to the worktree",
      );
      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> }; }. */ JSON.parse((await r.runSdRaw(["opened"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> };
      };
      assert.ok(
        opened.data.changelists.flatMap((c) => c.files).some((f) => f.path === "conf.txt"),
        "the restored default-CL edit is re-opened after recovery, not stranded",
      );
      assert.equal(
        fs.existsSync(path.join(r.workspaceWorktreeDir(), "carry-journal.json")),
        false,
        "the journal is cleared after recovery",
      );
    } finally {
      r.destroy();
    }
  });

  it("refuses every worktree/ref mutator while a carry journal is present", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      simulateUnrecordedCarry(r, "conf.txt");

      const cmds: string[][] = [
        ["stream", "create", "other"],
        ["stream", "switch", "default"],
        ["shelf", "restore", "x"],
        ["rewind", "conf.txt@HEAD"],
        ["revert", "conf.txt"],
        ["apply", "x.dpk"],
      ];
      for (const args of cmds) {
        const res = await r.runSdRaw(args);
        assert.notEqual(res.status, 0, `${args[0]} must refuse while the carry journal is present`);
        assert.match(JSON.parse(res.stdout).error, /interrupted|pull|recover/i, `${args[0]} hint`);
      }
    } finally {
      r.destroy();
    }
  });

  it("vdiff revertCl refuses while a carry journal is present (guard lives in revertOpenedFiles)", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      await makeConflict(r);
      simulateUnrecordedCarry(r, "conf.txt");
      // Drive the REAL vdiff action handler, not the CLI wrapper, so the gate is
      // proven to live in revertOpenedFiles where every caller is covered.
      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });
      await assert.rejects(
        () => handleVdiffAction(ctx, { action: "revertCl", cl: "default" }, () => []),
        /interrupted|pull|recover/i,
        "vdiff revertCl must refuse while the carry journal is present",
      );
    } finally {
      r.destroy();
    }
  });

  it("vdiff actions refuse while an unsubmit transaction is incomplete", async () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      assert.equal((await r.runSd(["opened"])).status, 0);
      const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });
      const oldTip = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const parent = r.runGit(["rev-parse", "HEAD^"]).stdout.trim();
      writeUnsubmitTransaction(ctx.workspaceDir, ctx.wtName, {
        version: 1,
        operationId: "vdiff-guard",
        targetRef: "refs/heads/main",
        stream: null,
        oldTip,
        parent,
        expected: [],
        changelist: "1",
        recoveryRef: "refs/sd/recovery/unsubmit/vdiff-guard",
        phase: "prepared",
        createdAt: new Date().toISOString(),
        updatedAt: new Date().toISOString(),
      });

      await assert.rejects(
        () => handleVdiffAction(ctx, { action: "revertCl", cl: "default" }, () => []),
        /unsubmit operation vdiff-guard is incomplete/i,
      );
    } finally {
      r.destroy();
    }
  });
});
