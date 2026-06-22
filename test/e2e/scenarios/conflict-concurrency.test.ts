// Concurrency hardening for the carried-conflict gate.
//
// `sd pull` (streamReconcile) must materialize worktree conflict markers AND
// persist conflicts.json as one atomic step under the SIDECAR lock. If the
// record were written after the lock released, a concurrent pack/submit could
// read an empty record while marker bytes already sit in the worktree and
// serialize them. These tests freeze reconcile mid-critical-section with a
// deterministic file barrier and inspect on-disk state, proving the record is
// present before the lock is released — no flaky timing race.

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

describe("sd pull writes the conflict record atomically with the markers", () => {
  it("conflicts.json holds the record while reconcile is still frozen under the lock", { skip: skipAll }, async () => {
    const r = seedRepo();
    let release: (() => void) | null = null;
    try {
      arrangeConflict(r);
      const sidecar = r.sidecarRepoDir();
      const barrier = path.join(sidecar, ".conflict-barrier");
      const conflictsJson = path.join(r.sidecarWorktreeDir(), "conflicts.json");
      const confTxt = path.join(r.cwd, "conf.txt");

      // Arm the barrier so reconcile freezes at the end of its critical section.
      fs.writeFileSync(barrier, "");
      const child = r.spawnSdRaw(["pull"]);
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };

      // Wait until reconcile has materialized the worktree markers; at that
      // point it is paused at the barrier with the SIDECAR lock still held.
      const reached = await pollUntil(
        () => fs.existsSync(confTxt) && fs.readFileSync(confTxt, "utf8").includes("<<<<<<<"),
        20_000,
      );
      assert.ok(reached, "reconcile materialized the worktree markers and reached the barrier");

      // The record MUST already be on disk while the lock is still held, so a
      // concurrent reader can never observe markers without the record.
      assert.ok(fs.existsSync(conflictsJson), "conflicts.json exists at the barrier");
      const state = JSON.parse(fs.readFileSync(conflictsJson, "utf8")) as { conflicts: Array<{ path: string }> };
      assert.ok(
        state.conflicts.some((c) => c.path === "conf.txt"),
        `conf.txt recorded before the lock releases: ${JSON.stringify(state)}`,
      );

      // Release reconcile and let it finish cleanly.
      release();
      release = null;
      const done = await pollUntil(() => child.exitCode !== null, 20_000);
      assert.ok(done, "pull completed after the barrier was lifted");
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
      const sidecar = r.sidecarRepoDir();
      const barrier = path.join(sidecar, ".conflict-barrier");
      const confTxt = path.join(r.cwd, "conf.txt");

      fs.writeFileSync(barrier, "");
      const pull = r.spawnSdRaw(["pull"]);
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };
      const reached = await pollUntil(
        () => fs.existsSync(confTxt) && fs.readFileSync(confTxt, "utf8").includes("<<<<<<<"),
        20_000,
      );
      assert.ok(reached, "reconcile reached the barrier holding the lock");

      // Start a pack while reconcile is frozen holding SIDECAR. By construction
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
