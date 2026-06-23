import { conflictsPath } from "./paths.js";
import { readJsonStrict, writeJsonAtomic } from "./pending.js";
import type { ConflictState } from "../domain/types.js";

// The on-disk schema version for conflicts.json. Bump this when the shape
// changes; readConflicts refuses any version it does not recognize so a newer
// store is never silently misread by an older soda.
const CONFLICTS_VERSION = 1 as const;

const EMPTY: ConflictState = { version: 1, conflicts: [] };

/**
 * Read the carried-conflict store for a worktree. Strict and fail-loud: a
 * corrupt or future-versioned store raises rather than resetting, because a
 * conflict is unresolved user work and must never be dropped silently.
 */
export function readConflicts(workspaceDir: string, wtName: string): ConflictState {
  const state = readJsonStrict<ConflictState>(conflictsPath(workspaceDir, wtName), structuredClone(EMPTY));
  if (state.version !== CONFLICTS_VERSION) {
    throw new Error(
      `workspace conflicts.json is version ${state.version}, but this soda speaks version ${CONFLICTS_VERSION}. ` +
        `Upgrade soda; it will not silently misread a newer conflict store.`,
    );
  }
  return state;
}

/**
 * Persist conflicts.json. conflicts.json lives in the WORKSPACE lock domain
 * because reconcile materializes worktree markers under the WORKSPACE lock and the
 * record must be written atomically with them. Every writer (reconcile, resolve)
 * and every gate reader (submit, pack, shelve) already holds the WORKSPACE lock
 * when it touches the store, so this writer is intentionally lock-free: taking
 * the WORKSPACE lock here would re-enter a lock the caller already holds and
 * deadlock. Callers that are NOT already under the WORKSPACE lock must wrap this
 * in `withLock(workspaceDir, ...)`.
 */
export function writeConflictsDirect(workspaceDir: string, wtName: string, state: ConflictState): void {
  writeJsonAtomic(conflictsPath(workspaceDir, wtName), state);
}
