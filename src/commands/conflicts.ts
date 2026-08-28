import { StructuredResult } from "../domain/StructuredResult.js";
import { runReadCommand } from "../runtime.js";
import { readConflicts } from "../workspace/conflicts.js";
import { readPending } from "../workspace/pending.js";
import { previewAutoDiscoveredPending } from "../reconcile/autoDiscovery.js";
import { conflictOwners } from "./conflictView.js";
import { chunksOf } from "../merge/conflictRegions.js";
import { joinLines } from "../chunks/lines.js";
import type { ChunkSide } from "../chunks/materialize3.js";
import type { CarryConflict, PendingState, SdGlobalOpts } from "../domain/types.js";
import type { JsonObject } from "../domain/json.js";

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
 * recorded when the conflict was carried, so a later `sd assign` or chunk
 * re-assignment is reflected instead of reporting a stale owner.
 */
export function buildConflictsResult(
  workspaceDir: string,
  wtName: string,
  opts: { repoRoot?: string; chunks?: boolean; pending?: PendingState } = {},
): StructuredResult {
  const records: Array<JsonObject> = [];
  const { conflicts } = readConflicts(workspaceDir, wtName);
  const pending = opts.pending ?? readPending(workspaceDir, wtName);
  for (const c of conflicts) {
    const owners = conflictOwners(pending, c);
    if (opts.chunks && opts.repoRoot !== undefined) {
      addChunkRecords(records, c, owners, opts.repoRoot);
      continue;
    }
    records.push({
      path: c.path,
      cls: owners,
      currentRef: c.currentRef?.ref ?? null,
      otherRef: c.otherRef?.ref ?? null,
      // The full three-way triple as base64 bytes (null = the side is absent), so
      // an agent can read the conflict as data instead of re-parsing worktree
      // markers. Presence is preserved by the null check.
      base: c.base,
      ours: c.ours,
      theirs: c.theirs,
    });
  }
  return new StructuredResult("conflicts", records);
}

/** Append one object per conflict chunk of `c`, derived on demand. A side whose
 *  file is absent (a delete/modify) is reported as null, reusing the same
 *  null-side convention as the whole-file `sd conflicts` view so an agent reads
 *  "this side deletes the file" without a separate flag. */
function addChunkRecords(records: Array<JsonObject>, c: CarryConflict, owners: string[], repoRoot: string): void {
  const { chunks } = chunksOf(repoRoot, c);
  let ordinal = 0;
  for (const chunk of chunks) {
    if (chunk.kind !== "conflict") {
      continue;
    }
    const decision = c.decisions?.[chunk.id];
    const rec: JsonObject = {
      path: c.path,
      cls: owners,
      chunk: chunk.id,
      ordinal,
      currentRef: c.currentRef?.ref ?? null,
      otherRef: c.otherRef?.ref ?? null,
      base: sideB64(chunk.base),
      ours: sideB64(chunk.ours),
      theirs: sideB64(chunk.theirs),
      current: sideB64(chunk.ours),
      incoming: sideB64(chunk.theirs),
      advice: [
        `Inspect current, incoming, and base before resolving ${c.path}.`,
        `Resolve with: sd resolve ${c.path} -c ${chunk.id} -u|-i|-b.`,
      ],
      status: decision ? "resolved" : "unresolved",
    };
    if (decision) {
      rec.accepted = decision.ref;
    }
    records.push(rec);
    ordinal++;
  }
}

/** base64 of a chunk side's lines, or null when the side is absent (deleted). */
function sideB64(side: ChunkSide): string | null {
  return side.present ? joinLines(side.lines).toString("base64") : null;
}


export function registerConflicts(globals: SdGlobalOpts) {
  return async (cmdOpts: { chunks?: boolean } = {}) => {
    return runReadCommand("conflicts", globals, async (ctx) =>
      buildConflictsResult(ctx.workspaceDir, ctx.wtName, {
        repoRoot: ctx.repoRoot,
        chunks: cmdOpts.chunks,
        // Read-only runners skip auto-discovery, so ownership is resolved
        // against the same overlay a mutating runner would have persisted.
        pending: previewAutoDiscoveredPending(
          readPending(ctx.workspaceDir, ctx.wtName),
          ctx.repoRoot,
          undefined,
          undefined,
          { persistExplicitRebase: false },
        ).pending,
      }),
    );
  };
}
