// Durable carry recovery (case 2): a reconcile that crashed after writing the
// conflicts.json record but before flushing the worktree markers leaves the
// file at the rebased base (`theirs`) with the durable record intact. `sd pull`
// and `sd resolve` must re-materialize the markers from the record so the
// carried edit (`ours`) is never dropped and never silently resolved-to-base.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

/** Produce a real edit/edit carried conflict on conf.txt and stay on the stream. */
function makeConflict(r: TestRepo): void {
  r.runSd(["stream", "feature-x"]);
  r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
  assert.equal(r.runSd(["submit", "-d", "stream edit"]).status, 0);
  r.runSd(["stream", "default"]);
  r.open("edit", ["conf.txt"], { content: "BASE-CHANGED\n" });
  assert.equal(r.runSd(["submit", "-d", "main edit"]).status, 0);
  r.runSd(["stream", "feature-x"]);
  fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING\n");
  assert.equal(r.runSdRaw(["pull"]).status, 0);
}

interface ConflictRecord {
  path: string;
  theirs: string | null;
  materialized?: string;
}

/** Simulate a crash after the record but before the markers: file == theirs and
 * the record's viewFlushed is false (markers never flushed). */
function dropMarkersToTheirs(r: TestRepo, p: string): void {
  const cj = path.join(r.sidecarWorktreeDir(), "conflicts.json");
  const state = JSON.parse(fs.readFileSync(cj, "utf8")) as {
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
  it("sd pull restores the markers from the record after an interrupted reconcile", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      dropMarkersToTheirs(r, "conf.txt");

      assert.equal(r.runSdRaw(["pull"]).status, 0);
      const live = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");
      assert.ok(live.includes("<<<<<<<"), "pull re-materialized the conflict markers");
      assert.ok(live.includes("PENDING"), "the carried edit (ours) is back in the markers");
    } finally {
      r.destroy();
    }
  });

  it("sd resolve re-materializes and refuses instead of silently accepting the base", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      dropMarkersToTheirs(r, "conf.txt");

      const res = r.runSdRaw(["resolve", "conf.txt"]);
      assert.notEqual(res.status, 0, "resolve must not silently clear an interrupted conflict");
      // The record must survive and the markers be restored.
      const conflicts = JSON.parse(r.runSdRaw(["conflicts"]).stdout) as { data: unknown[] };
      assert.notEqual(conflicts.data.length, 0, "the conflict record is preserved");
      assert.ok(
        fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8").includes("<<<<<<<"),
        "resolve re-materialized the markers",
      );
    } finally {
      r.destroy();
    }
  });

  it("does not re-materialize a genuine resolution that differs from the base", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      // The user reconciles to content that is NOT the base: a real resolution.
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "RESOLVED\n");

      const res = r.runSdRaw(["resolve", "conf.txt"]);
      assert.equal(res.status, 0, res.stderr);
      const conflicts = JSON.parse(r.runSdRaw(["conflicts"]).stdout) as { data: unknown[] };
      assert.deepEqual(conflicts.data, [], "a genuine resolution clears normally, no false heal");
      assert.equal(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), "RESOLVED\n", "resolution kept");
    } finally {
      r.destroy();
    }
  });

  it("lets the user accept the base verbatim on a completed conflict without a heal loop", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r); // viewFlushed:true after a completed pull
      // The user resolves by accepting the incoming base bytes verbatim.
      const cj = path.join(r.sidecarWorktreeDir(), "conflicts.json");
      const rec = (JSON.parse(fs.readFileSync(cj, "utf8")) as { conflicts: ConflictRecord[] }).conflicts.find(
        (c) => c.path === "conf.txt",
      )!;
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), Buffer.from(rec.theirs!, "base64"));

      const res = r.runSdRaw(["resolve", "conf.txt"]);
      assert.equal(res.status, 0, "accepting the base on a flushed conflict resolves, no re-materialize loop");
      const conflicts = JSON.parse(r.runSdRaw(["conflicts"]).stdout) as { data: unknown[] };
      assert.deepEqual(conflicts.data, [], "the conflict is cleared");
      assert.ok(
        !fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8").includes("<<<<<<<"),
        "no markers were re-materialized",
      );
    } finally {
      r.destroy();
    }
  });

  it("sd pull -n (preview) does not mutate the worktree while recovering", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
    try {
      makeConflict(r);
      dropMarkersToTheirs(r, "conf.txt");
      const before = fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8");

      assert.equal(r.runSdRaw(["pull", "-n"]).status, 0);
      assert.equal(
        fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"),
        before,
        "preview must not re-materialize markers",
      );
    } finally {
      r.destroy();
    }
  });
});
