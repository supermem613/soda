import { fs } from "../platform/hostFs.js";
import { mergeTransactionPath } from "./paths.js";
import { readJsonStrict, writeJsonAtomic } from "./pending.js";
import type { MergeTransaction } from "../domain/types.js";
import { z } from "zod";

// The on-disk schema version this soda writes for merge-transaction.json. v2
// added the durable `partialTree` + `conflictPaths` that finalize needs; a v1
// transaction (no partial tree) cannot be finalized correctly, so it is refused
// loudly rather than mis-finalized. A higher version is refused for the same
// reason: an in-flight merge recorded by a newer soda is never silently dropped.
const MERGE_TRANSACTION_VERSION = 2 as const;
const ownershipFinalizationSchema = z.object({
  operationId: z.string().min(1),
  commit: z.string().regex(/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/),
}).strict();

/**
 * The durable sidecar for an in-flight conflicted merge. It lives in the
 * WORKSPACE lock domain alongside conflicts.json: it is written with the conflict
 * records (before the markers) and retained through ownership and index cleanup.
 * The finalization identity binds retries to the same two-parent commit.
 */
export function readMergeTransaction(workspaceDir: string, wtName: string): MergeTransaction | null {
  const p = mergeTransactionPath(workspaceDir, wtName);
  if (!fs.existsSync(p)) {
    return null;
  }
  const txn = readJsonStrict<MergeTransaction | null>(p, null);
  if (txn === null) {
    return null;
  }
  if (txn.version !== MERGE_TRANSACTION_VERSION) {
    throw new Error(
      `workspace merge-transaction.json is version ${txn.version}, but this soda speaks version ${MERGE_TRANSACTION_VERSION}. ` +
        `An in-flight merge from an incompatible soda cannot be finalized safely. ` +
        `Discard it by deleting .sd's merge-transaction.json and conflicts.json for this worktree, then re-run the merge.`,
    );
  }
  if (txn.ownershipFinalization !== undefined) {
    ownershipFinalizationSchema.parse(txn.ownershipFinalization);
  }
  return txn;
}

/**
 * Persist the merge transaction. Lock-free by the same contract as
 * writeConflictsDirect: every caller already holds the WORKSPACE lock, so taking
 * it here would re-enter and deadlock.
 */
export function writeMergeTransactionDirect(
  workspaceDir: string,
  wtName: string,
  txn: MergeTransaction,
): void {
  writeJsonAtomic(mergeTransactionPath(workspaceDir, wtName), txn);
}

/** Drop the transaction after the commit and ownership cleanup are durable. */
export function deleteMergeTransaction(workspaceDir: string, wtName: string): void {
  const p = mergeTransactionPath(workspaceDir, wtName);
  if (fs.existsSync(p)) {
    fs.rmSync(p, { force: true });
  }
}

export function mergeTransactionExists(workspaceDir: string, wtName: string): boolean {
  return fs.existsSync(mergeTransactionPath(workspaceDir, wtName));
}
