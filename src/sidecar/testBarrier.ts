import fs from "node:fs";
import path from "node:path";

/**
 * Deterministic test barriers for proving lock-ordering invariants without flaky
 * timing races. A barrier is a named sentinel file under the sidecar dir. When a
 * test drops `barrierPath(sidecarDir, name)`, the production code that calls
 * `awaitBarrier(sidecarDir, name)` at a chosen point pauses and polls until the
 * test removes the sentinel, letting the test inspect on-disk state mid-flight
 * and control the interleaving precisely.
 *
 * In normal use the sentinel never exists, so each barrier is a single
 * `existsSync` check with zero behavioral effect. The poll interval is bounded
 * and the total wait is capped, and a stale sentinel fails loud rather than
 * silently stalling a real run.
 */
const POLL_INTERVAL_MS = 50;
const MAX_WAIT_MS = 30_000;

export function barrierPath(sidecarDir: string, name: string): string {
  return path.join(sidecarDir, `.${name}`);
}

export async function awaitBarrier(sidecarDir: string, name: string): Promise<void> {
  const sentinel = barrierPath(sidecarDir, name);
  if (!fs.existsSync(sentinel)) {
    return;
  }
  const deadline = Date.now() + MAX_WAIT_MS;
  while (fs.existsSync(sentinel) && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, POLL_INTERVAL_MS));
  }
  if (fs.existsSync(sentinel)) {
    throw new Error(
      `test barrier sentinel ${sentinel} was not cleared within ${MAX_WAIT_MS}ms. ` +
        `This file is a test-only hook; remove it.`,
    );
  }
}
