import { awaitBarrier, barrierPath as genericBarrierPath } from "./testBarrier.js";

/**
 * The carried-conflict barrier. `sd pull` calls `awaitConflictBarrier` after
 * writing the conflicts.json record and before flushing the worktree markers,
 * so a test can freeze reconcile there and prove the record-before-markers
 * crash-atomic ordering. See `testBarrier.ts` for the generic mechanism.
 */
const CONFLICT_BARRIER = "conflict-barrier";

export function barrierPath(sidecarDir: string): string {
  return genericBarrierPath(sidecarDir, CONFLICT_BARRIER);
}

export async function awaitConflictBarrier(sidecarDir: string): Promise<void> {
  return awaitBarrier(sidecarDir, CONFLICT_BARRIER);
}
