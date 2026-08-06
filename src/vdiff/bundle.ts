import { readHeadDirect } from "../git/head.js";
import { currentStream, readStreams } from "../workspace/streams.js";
import { depotToRepoRel } from "../runtime.js";
import { orderedChangelists } from "../commands/diff.js";
import type { PendingState } from "../domain/types.js";
import type { SdContext } from "../context.js";
import type { VdiffRecord } from "../review/records.js";

export interface VdiffMetaFields {
  root: string;
  branch: string;
  stream: string;
}

/**
 * The local identity the vdiff sidebar header shows: the repo root path and the
 * branch/stream this window is diffing. Read once per bundle build, never per
 * file, so the cheap manifest carries it without touching the diff engine.
 */
export function vdiffMetaFields(ctx: SdContext): VdiffMetaFields {
  const head = readHeadDirect(ctx.repoRoot);
  const branch = head.ref ? head.ref.replace(/^refs\/heads\//, "") : "(detached)";
  const stream = currentStream(readStreams(ctx.workspaceDir), ctx.wtName);
  return { root: ctx.repoRoot, branch, stream };
}

/**
 * Fold the local identity into the bundle's single `kind:"meta"` record. The
 * diff engine only knows the head sha, so root/branch/stream are joined here
 * where the live context is in hand. A bundle with no meta record gets one so
 * the header still renders.
 */
export function enrichVdiffMeta(records: VdiffRecord[], ctx: SdContext): VdiffRecord[] {
  const fields = vdiffMetaFields(ctx);
  let found = false;
  const out = sortVdiffFileRecords(records).map((record) => {
    if (record.kind === "meta") {
      found = true;
      return { ...record, ...fields };
    }
    return record;
  });
  if (!found) {
    out.unshift({ kind: "meta", head: "", ...fields });
  }
  return out;
}

export function sortVdiffFileRecords(records: readonly VdiffRecord[]): VdiffRecord[] {
  return [...records].sort((a, b) => {
    const aKind = String(a.kind ?? "");
    const bKind = String(b.kind ?? "");
    if (aKind === "meta" || bKind === "meta") {
      return aKind === bKind ? 0 : aKind === "meta" ? -1 : 1;
    }
    if (aKind === "file" && bKind === "file") {
      return compareVdiffFileRecords(a, b);
    }
    if (aKind === "file" || bKind === "file") {
      return aKind === "file" ? -1 : 1;
    }
    return 0;
  });
}

function compareVdiffFileRecords(a: VdiffRecord, b: VdiffRecord): number {
  const pathCompare = String(a.path ?? "").replace(/\\/g, "/").localeCompare(String(b.path ?? "").replace(/\\/g, "/"));
  if (pathCompare !== 0) {
    return pathCompare;
  }
  return String(a.cl ?? "default").localeCompare(String(b.cl ?? "default"));
}

/**
 * The cheap sidebar manifest: one lightweight `kind:"file"` row per opened file,
 * carrying only path/cl/action/type and NO diff or content. Mirrors the no-arg
 * bundle enumeration exactly (orderedChangelists -> ch.files, change:cl) so the
 * list matches what the full bundle would show, without running git diff or
 * reading any blob. The viewer fetches each file's body from /file on demand.
 */
export function manifestFileRecords(pending: PendingState): VdiffRecord[] {
  const records: VdiffRecord[] = [];
  for (const [cl, ch] of orderedChangelists(pending.changelists)) {
    for (const f of ch.files) {
      records.push({ kind: "file", path: depotToRepoRel(f.depotPath), action: f.action, cl, type: f.type });
    }
  }
  return sortVdiffFileRecords(records);
}
