import { fs } from "../platform/hostFs.js";
import path from "node:path";

/**
 * Deterministic test barriers for proving lock-ordering invariants without flaky
 * timing races. A barrier is a named sentinel file under the workspace dir. When a
 * test drops `barrierPath(workspaceDir, name)`, the production code that calls
 * `awaitBarrier(workspaceDir, name)` at a chosen point pauses and polls until the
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

export function barrierPath(workspaceDir: string, name: string): string {
  return path.join(workspaceDir, `.${name}`);
}

export function barrierReachedPath(workspaceDir: string, name: string): string {
  return path.join(workspaceDir, `.${name}.reached`);
}

export async function awaitBarrier(workspaceDir: string, name: string): Promise<void> {
  const sentinel = barrierPath(workspaceDir, name);
  if (!fs.existsSync(sentinel)) {
    return;
  }
  const reached = barrierReachedPath(workspaceDir, name);
  fs.writeFileSync(reached, "");
  const deadline = Date.now() + MAX_WAIT_MS;
  try {
    while (fs.existsSync(sentinel) && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, POLL_INTERVAL_MS));
    }
    if (fs.existsSync(sentinel)) {
      throw new Error(
        `test barrier sentinel ${sentinel} was not cleared within ${MAX_WAIT_MS}ms. ` +
          `This file is a test-only hook; remove it.`,
      );
    }
  } finally {
    fs.rmSync(reached, { force: true });
  }
}
