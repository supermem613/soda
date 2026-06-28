// Submit must be resilient to crashing between the durable commit and the
// pending cleanup. `sd submit` advances the ref under the workspace lock, then
// prunes the submitted files from the changelist as a SEPARATE step after the
// lock is released. If the process dies in that window the commit is in HEAD but
// the changelist still lists the files, so `sd opened` reports phantom opened
// files while `git status` is clean.
//
// The contract under test: the NEXT sd command self-heals. An opened entry whose
// change is already fully reflected in HEAD is retired during reconcile, so the
// crashed submit leaves no ghost-opened file behind.
//
// Deterministic via the submit barrier: freeze submit after the commit lands,
// then KILL it (a crash) before it can run the cleanup.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

const sleep = (ms: number) => new Promise((res) => setTimeout(res, ms));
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

describe("submit is resilient to crashing between the commit and the pending cleanup", () => {
  it("self-heals a committed-but-uncleaned changelist on the next command", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["m.txt", "v1\n", "c1"]] });
    let release: (() => void) | null = null;
    try {
      // Promote an edit into a named CL so it is user-promised (auto=false) and
      // would normally survive auto-discovery after the commit.
      await r.open("edit", ["m.txt"], { content: "v2\n" });
      assert.equal((await r.runSd(["change", "cl1"])).status, 0);
      assert.equal((await r.runSd(["reopen", "-c", "cl1", "m.txt"])).status, 0);
      const beforeHead = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const barrier = path.join(r.workspaceRepoDir(), ".submit-barrier");
      fs.writeFileSync(barrier, "");
      release = () => {
        if (fs.existsSync(barrier)) {
          fs.rmSync(barrier, { force: true });
        }
      };

      const child = r.spawnSdRaw(["submit", "-c", "cl1", "-d", "commit m"]);

      // Wait until the commit landed: submit advanced HEAD and is now frozen at
      // the barrier, having NOT yet run the pending cleanup.
      const committed = await pollUntil(
        () => r.runGit(["rev-parse", "HEAD"]).stdout.trim() !== beforeHead,
        20_000,
      );
      assert.ok(committed, "submit committed and reached the barrier");

      // The commit lands INSIDE the workspace lock; the barrier (where submit now
      // parks) is AFTER that lock releases. Wait for the workspace lock to clear
      // so the crash strands no held lock, isolating the phantom-opened defect.
      const wsLockDir = path.join(r.workspaceRepoDir(), ".lock.lock");
      assert.ok(
        await pollUntil(() => !fs.existsSync(wsLockDir), 20_000),
        "submit released the workspace lock and parked at the barrier",
      );

      // Crash: kill submit before it prunes cl1.
      child.kill("SIGKILL");
      assert.ok(
        await pollUntil(() => child.exitCode !== null || child.signalCode !== null, 20_000),
        "submit process ended",
      );
      release();
      release = null;

      // A crashed submit leaves its submit-atomic lock orphaned. Self-heal
      // defers to an in-flight submit, so represent the realistic next-command-
      // after-crash state where that lock has been reclaimed (proper-lockfile
      // drops it once it goes stale; a clean process exit drops it immediately).
      const submitLock = path.join(r.workspaceWorktreeDir(), "submit-atomic", ".lock.lock");
      fs.rmSync(submitLock, { recursive: true, force: true });

      // The commit is durable; m.txt is in HEAD. The changelist still lists it,
      // but the next sd command must retire it as already-consumed.
      assert.equal(r.runGit(["show", "HEAD:m.txt"]).stdout, "v2\n", "m.txt was committed");
      const openedRes = await r.runSdRaw(["opened"]);
      assert.equal(
        openedRes.status,
        0,
        `sd opened must succeed after a crashed submit: status=${openedRes.status} stderr=${openedRes.stderr} stdout=${openedRes.stdout}`,
      );
      const opened = JSON.parse(openedRes.stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path?: string }> }> };
      };
      const ghost = opened.data.changelists.flatMap((c) => c.files).find((f) => f.path === "m.txt");
      assert.ok(!ghost, `m.txt must not stay opened after a crashed submit: ${JSON.stringify(opened.data)}`);
    } finally {
      if (release) {
        release();
      }
      r.destroy();
    }
  });
});
