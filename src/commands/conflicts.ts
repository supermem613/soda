import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { readConflicts } from "../workspace/conflicts.js";
import { readPending } from "../workspace/pending.js";
import { conflictOwners } from "./conflictView.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd conflicts — list the carried conflicts a stream `sd pull` recorded. Each
 * record names the path and owning changelist and which structured sides are
 * present (an add has no `base`; a delete has no `ours`). The materialized
 * markers live in the worktree file; resolve them and run `sd resolve <path>`,
 * or just edit the markers away and the next pull clears the conflict.
 *
 * Owning changelists are derived from live pending state, not the snapshot
 * recorded when the conflict was carried, so a later `sd reopen` or chunk
 * re-assignment is reflected instead of reporting a stale owner.
 */
export function buildConflictsResult(workspaceDir: string, wtName: string): ResultSet {
  const rs = new ResultSet("conflicts");
  const { conflicts } = readConflicts(workspaceDir, wtName);
  const pending = readPending(workspaceDir, wtName);
  for (const c of conflicts) {
    const owners = conflictOwners(pending, c);
    const fields = [
      { tag: "path", value: c.path },
      ...owners.map((cl) => ({ tag: "cl", value: cl })),
      { tag: "base", value: c.base !== null },
      { tag: "ours", value: c.ours !== null },
      { tag: "theirs", value: c.theirs !== null },
    ];
    rs.addRecord(fields, `${c.path} (${owners.join(", ")})`);
  }
  return rs;
}

export function registerConflicts(globals: SdGlobalOpts) {
  return async () => {
    return runCommand("conflicts", globals, async (ctx) => buildConflictsResult(ctx.workspaceDir, ctx.wtName));
  };
}
