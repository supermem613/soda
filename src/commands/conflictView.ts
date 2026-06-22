import type { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel } from "../runtime.js";
import type { CarryConflict, PendingState } from "../domain/types.js";

/**
 * Changelists whose pending entries currently own `path`. The stored
 * `CarryConflict.cls` is a snapshot from the moment the conflict was carried;
 * a later `sd reopen` or chunk re-assignment moves the file without rewriting
 * the conflict record, so the everyday views must derive owners from live
 * pending state. Empty means the path is not opened (e.g. the user edited the
 * content back to HEAD but has not run `sd resolve` yet).
 */
export function liveOwners(pending: PendingState, path: string): string[] {
  const owners: string[] = [];
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    if (ch.files.some((f) => depotToRepoRel(f.depotPath) === path)) {
      owners.push(cl);
    }
  }
  return owners;
}

/**
 * The changelists to report for a carried conflict: the live owners when the
 * file is still opened, otherwise the recorded owners (the conflict outlives
 * its opened entry until `sd resolve` clears it).
 */
export function conflictOwners(pending: PendingState, c: CarryConflict): string[] {
  const live = liveOwners(pending, c.path);
  return live.length > 0 ? live : c.cls;
}

/**
 * Append a `kind: "conflict"` record per carried conflict to an everyday view
 * (`sd status`, `sd opened`). The point is discoverability: a carried conflict
 * must be visible in the daily loop, not only via a separate `sd conflicts`
 * call or by stumbling on the worktree markers. The detailed structured sides
 * (base/ours/theirs) stay in `sd conflicts`; the everyday view names the path
 * and every live owning changelist so an agent knows what to resolve and where.
 */
export function addConflictRecords(rs: ResultSet, conflicts: CarryConflict[], pending: PendingState): void {
  for (const c of conflicts) {
    const owners = conflictOwners(pending, c);
    rs.addRecord(
      [
        { tag: "kind", value: "conflict" },
        { tag: "path", value: c.path },
        ...owners.map((cl) => ({ tag: "cl", value: cl })),
      ],
      `  conflict\t${c.path}\t(${owners.join(", ")})`,
    );
  }
}
