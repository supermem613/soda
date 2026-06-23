// Concurrency and crash-atomicity for the carried-conflict gate.
//
// `sd pull` (streamReconcile) persists the conflicts.json record BEFORE flushing
// the worktree markers, both under the WORKSPACE lock. That ordering is the
// crash-atomicity guarantee: a crash (or any interruption) between the two
// leaves a record with no markers — which submit/pack/shelve already refuse —
// instead of markers with no record, which would leak raw marker text. These
// tests freeze reconcile mid-critical-section with a deterministic file barrier
// and inspect on-disk state, proving the record lands before the markers and
// that a concurrent reader refuses — no flaky timing race.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable, type RunResult } from "../harness.js";

const skipAll = !distAvailable();

/** Repo seeded so a stream pull will carry a pending edit into a conflict. */
function seedRepo(): TestRepo {
  return new TestRepo({ seed: [["base.txt", "L1\n", "c1"], ["conf.txt", "orig\n", "c2"]] });
}

/**
 * Drive conf.txt into a carried conflict the same way conflicts-cmd does, but
 * leave the final `sd pull` to the caller so a barrier can freeze it.
 */
function arrangeConflict(r: TestRepo): void {
  r.runSd(["stream", "feature-x"]);
  r.open("edit", ["base.txt"], { content: "L1\nSTREAM\n" });
  assert.equal(r.runSd(["submit", "-d", "stream edit"]).status, 0);
  r.runSd(["stream", "default"]);
  r.open("edit", ["conf.txt"], { content: "BASE-CHANGED\n" });
  assert.equal(r.runSd(["submit", "-d", "main edit"]).status, 0);
  r.runSd(["stream", "feature-x"]);
  fs.writeFileSync(path.join(r.cwd, "conf.txt"), "PENDING\n");
}

const sleep = (ms: number) => new Promise((res) => setTimeout(res, ms));

/** Poll a predicate at a bounded cadence until true or the deadline passes. */
async function pollUntil(pred: () => boolean, timeoutMs: number): Promise<boolean> {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (pred()) {
      return true;
    }
    await sleep(25);
  }
  return pred();
}

describe("sd pull writes the conflict record before the worktree markers", () => {
  it("the record is on disk while the markers are not yet flushed (crash-atomic ordering)", { skip: skipAll }, async () => {
    const r = seedRepo();
    let release: (() => void) | null = null;
    try {
      arrangeConflict(r);
      const workspace = r.workspaceRepoDir();
      const barrier = path.join(workspace, ".conflict-barrier");
      const conflictsJson = path.join(r.workspaceWorktreeDir(), "conflicts.json");
      const confTxt = path.join(r.cwd, "conf.txt");

      // Arm the barrier so reconcile freezes between writing the conflict record
      // and flushing the worktree markers.
      fs.writeFileSync(barrier, "");
      const child = r.spawnSdRaw(["pull"]);
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };

      // Wait until reconcile has written the conflict record; at that point it is
      // paused at the barrier with the WORKSPACE lock still held, BEFORE the markers
      // are flushed. This is exactly the state a crash would leave.
      const recorded = await pollUntil(() => {
        if (!fs.existsSync(conflictsJson)) {
          return false;
        }
        const s = JSON.parse(fs.readFileSync(conflictsJson, "utf8")) as { conflicts: Array<{ path: string }> };
        return s.conflicts.some((c) => c.path === "conf.txt");
      }, 20_000);
      assert.ok(recorded, "conf.txt is recorded in conflicts.json while reconcile is frozen");

      // Crash-atomicity invariant: the record is on disk BEFORE the markers, so a
      // crash here leaves a record with no markers (which the gate refuses), never
      // markers with no record (which would leak marker text).
      const live = fs.existsSync(confTxt) ? fs.readFileSync(confTxt, "utf8") : "";
      assert.ok(!live.includes("<<<<<<<"), "worktree markers are NOT yet present at the barrier");

      // Release reconcile and let it finish cleanly; markers are flushed after.
      release();
      release = null;
      const done = await pollUntil(() => child.exitCode !== null, 20_000);
      assert.ok(done, "pull completed after the barrier was lifted");
      assert.ok(fs.readFileSync(confTxt, "utf8").includes("<<<<<<<"), "markers are flushed once reconcile completes");
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });
});

describe("a concurrent reader cannot finalize a file mid-reconcile", () => {
  it("sd pack run during a frozen reconcile waits, then refuses the now-recorded conflict", { skip: skipAll }, async () => {
    const r = seedRepo();
    let release: (() => void) | null = null;
    try {
      arrangeConflict(r);
      const workspace = r.workspaceRepoDir();
      const barrier = path.join(workspace, ".conflict-barrier");

      fs.writeFileSync(barrier, "");
      const pull = r.spawnSdRaw(["pull"]);
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };
      const conflictsJson = path.join(r.workspaceWorktreeDir(), "conflicts.json");
      const reached = await pollUntil(() => {
        if (!fs.existsSync(conflictsJson)) {
          return false;
        }
        const s = JSON.parse(fs.readFileSync(conflictsJson, "utf8")) as { conflicts: Array<{ path: string }> };
        return s.conflicts.some((c) => c.path === "conf.txt");
      }, 20_000);
      assert.ok(reached, "reconcile recorded the conflict and reached the barrier holding the lock");

      // Start a pack while reconcile is frozen holding WORKSPACE. By construction
      // it overlaps the reconcile: it cannot bootstrap past the held lock until
      // we release, so it necessarily observes the post-reconcile state.
      const packChild = r.spawnSdRaw(["pack", "default", "-o", r.abs("out.dpk")]);
      let packResult: RunResult | null = null;
      const chunks: Buffer[] = [];
      const errChunks: Buffer[] = [];
      packChild.stdout?.on("data", (d: Buffer) => chunks.push(d));
      packChild.stderr?.on("data", (d: Buffer) => errChunks.push(d));
      packChild.on("close", (code) => {
        packResult = { status: code ?? 0, stdout: Buffer.concat(chunks).toString(), stderr: Buffer.concat(errChunks).toString() };
      });

      // Release reconcile; pack then proceeds, sees the recorded conflict, refuses.
      release();
      release = null;
      const pullDone = await pollUntil(() => pull.exitCode !== null, 20_000);
      assert.ok(pullDone, "pull finished");
      const packDone = await pollUntil(() => packResult !== null, 20_000);
      assert.ok(packDone, "pack finished after the lock freed");
      assert.notEqual(packResult!.status, 0, "pack refused the conflicted CL");
      assert.match(`${packResult!.stdout}\n${packResult!.stderr}`, /conflict|resolve/i);
      assert.equal(fs.existsSync(r.abs("out.dpk")), false, "still no artifact: pack refused");
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });
});
