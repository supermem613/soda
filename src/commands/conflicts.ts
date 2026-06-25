import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { readConflicts } from "../workspace/conflicts.js";
import { readPending } from "../workspace/pending.js";
import { conflictOwners } from "./conflictView.js";
import { conflictRegionsOf } from "../merge/conflictRegions.js";
import { joinLines } from "../chunks/lines.js";
import type { CarryConflict, SdGlobalOpts } from "../domain/types.js";

/**
 * sd conflicts — list the carried conflicts a stream `sd pull` recorded. Each
 * record names the path, the owning changelist, the two side ref identities, and
 * the three structured sides (`base`/`ours`/`theirs`) as base64 bytes (null when a
 * side is absent: an add has no `base`; a delete has no `ours`). Emitting the
 * sides as data lets an agent read the full three-way triple without re-parsing
 * worktree markers. The markers also live in the worktree file; resolve them and run `sd resolve <path>`,
 * or just edit the markers away and the next pull clears the conflict.
 *
 * With `--chunks` (requires a repoRoot to re-derive regions), the output switches
 * to ONE record per conflict region: its content-addressed `chunk` id, the side
 * refs, the per-chunk `base`/`ours`/`theirs` bytes, and a `status` of `unresolved`
 * or `resolved` (with the `accepted` ref). The regions are derived on demand from
 * the stored sides, never stored. This is the per-chunk view a TUI / vdiff / agent
 * drives.
 *
 * Owning changelists are derived from live pending state, not the snapshot
 * recorded when the conflict was carried, so a later `sd reopen` or chunk
 * re-assignment is reflected instead of reporting a stale owner.
 */
export function buildConflictsResult(
  workspaceDir: string,
  wtName: string,
  opts: { repoRoot?: string; chunks?: boolean } = {},
): ResultSet {
  const rs = new ResultSet("conflicts");
  const { conflicts } = readConflicts(workspaceDir, wtName);
  const pending = readPending(workspaceDir, wtName);
  for (const c of conflicts) {
    const owners = conflictOwners(pending, c);
    if (opts.chunks && opts.repoRoot !== undefined) {
      addChunkRecords(rs, c, owners, opts.repoRoot);
      continue;
    }
    const fields = [
      { tag: "path", value: c.path },
      ...owners.map((cl) => ({ tag: "cl", value: cl })),
      { tag: "currentRef", value: c.currentRef?.ref ?? null },
      { tag: "otherRef", value: c.otherRef?.ref ?? null },
      // The full three-way triple as base64 bytes (null = the side is absent), so
      // an agent can read the conflict as data instead of re-parsing worktree
      // markers. Presence is preserved by the null check.
      { tag: "base", value: c.base },
      { tag: "ours", value: c.ours },
      { tag: "theirs", value: c.theirs },
    ];
    rs.addRecord(fields, `${c.path} (${owners.join(", ")})`);
  }
  return rs;
}

/** Append one record per conflict region of `c`, derived on demand. */
function addChunkRecords(rs: ResultSet, c: CarryConflict, owners: string[], repoRoot: string): void {
  const regions = conflictRegionsOf(repoRoot, c);
  let ordinal = 0;
  for (const region of regions) {
    if (region.kind !== "conflict") {
      continue;
    }
    const decision = c.decisions?.[region.id];
    rs.addRecord(
      [
        { tag: "path", value: c.path },
        ...owners.map((cl) => ({ tag: "cl", value: cl })),
        { tag: "chunk", value: region.id },
        { tag: "ordinal", value: ordinal },
        { tag: "currentRef", value: c.currentRef?.ref ?? null },
        { tag: "otherRef", value: c.otherRef?.ref ?? null },
        { tag: "base", value: joinLines(region.base).toString("base64") },
        { tag: "ours", value: joinLines(region.ours).toString("base64") },
        { tag: "theirs", value: joinLines(region.theirs).toString("base64") },
        { tag: "status", value: decision ? "resolved" : "unresolved" },
        ...(decision ? [{ tag: "accepted", value: decision.ref }] : []),
      ],
      `${c.path}#${ordinal} (${decision ? `resolved:${decision.ref}` : "unresolved"})`,
    );
    ordinal++;
  }
}

export function registerConflicts(globals: SdGlobalOpts) {
  return async (cmdOpts: { chunks?: boolean } = {}) => {
    return runCommand("conflicts", globals, async (ctx) =>
      buildConflictsResult(ctx.workspaceDir, ctx.wtName, { repoRoot: ctx.repoRoot, chunks: cmdOpts.chunks }),
    );
  };
}
