import { awaitBarrier, barrierPath as genericBarrierPath } from "./testBarrier.js";

/**
 * The carried-conflict barrier. `sd pull` calls `awaitConflictBarrier` after
 * writing the conflicts.json record and before flushing the worktree markers,
 * so a test can freeze reconcile there and prove the record-before-markers
 * crash-atomic ordering. See `testBarrier.ts` for the generic mechanism.
 */
const CONFLICT_BARRIER = "conflict-barrier";

export function barrierPath(workspaceDir: string): string {
  return genericBarrierPath(workspaceDir, CONFLICT_BARRIER);
}

export async function awaitConflictBarrier(workspaceDir: string): Promise<void> {
  return awaitBarrier(workspaceDir, CONFLICT_BARRIER);
}
