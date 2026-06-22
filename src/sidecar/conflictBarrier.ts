import fs from "node:fs";
import path from "node:path";

/**
 * Deterministic test barrier for the carried-conflict atomicity invariant.
 *
 * `sd pull` must write the conflict markers into the worktree AND persist
 * conflicts.json as one atomic step under the SIDECAR lock, so no concurrent
 * reader (pack, shelve, submit) can ever observe markers without the record.
 * That window is impossible to prove with a flaky timing race. Instead, when a
 * test drops the sentinel file at `barrierPath(sidecarDir)`, reconcile pauses at
 * the end of its critical section (markers and record already written, SIDECAR
 * still held) and polls until the test removes the sentinel. The test inspects
 * on-disk state while reconcile is frozen mid-lock, then releases it.
 *
 * In normal use the sentinel never exists, so this is a single `existsSync`
 * check with zero behavioral effect. The poll interval is bounded and the total
 * wait is capped so a forgotten sentinel can never hang a real run.
 */
const SENTINEL = ".conflict-barrier";
const POLL_INTERVAL_MS = 50;
const MAX_WAIT_MS = 30_000;

export function barrierPath(sidecarDir: string): string {
  return path.join(sidecarDir, SENTINEL);
}

export async function awaitConflictBarrier(sidecarDir: string): Promise<void> {
  const sentinel = barrierPath(sidecarDir);
  if (!fs.existsSync(sentinel)) {
    return;
  }
  const deadline = Date.now() + MAX_WAIT_MS;
  while (fs.existsSync(sentinel) && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, POLL_INTERVAL_MS));
  }
  // Fail loud rather than silently continuing. In real use the sentinel never
  // exists, so reaching the deadline means a stray file is masquerading as the
  // test barrier; surfacing it beats a silent multi-second stall on every pull.
  if (fs.existsSync(sentinel)) {
    throw new Error(
      `conflict barrier sentinel ${sentinel} was not cleared within ${MAX_WAIT_MS}ms. ` +
        `This file is a test-only hook; remove it.`,
    );
  }
}
