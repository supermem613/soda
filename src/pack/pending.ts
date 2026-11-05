import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { SodaError } from "../errors.js";
import { readPending } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { assertNoCarryJournal } from "../workspace/carryJournal.js";
import { depotToRepoRel } from "../runtime.js";
import { resolveFileType } from "../domain/fileType.js";
import { pal } from "../git/pal.js";
import { ConfigResolver } from "../config/resolver.js";
import {
  encodeManifest,
  facetNames,
  facetStem,
  SODA_WRITE_VERSION,
  type PackMeta,
  type PackRecord,
  type PackAction,
} from "./manifest.js";
import type { DpkEntry } from "./zip.js";
import { blobForm } from "../git/materialize.js";
import { projectCheckpointOwnership, type OwnershipResolution } from "../chunks/ownership.js";
import { readOwnershipResolution } from "../chunks/store.js";
import { assertResolvedChunkOwnership } from "../chunks/preflight.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { OpenAction, OpenedFile, PendingState } from "../domain/types.js";

/**
 * Shared pending-changelist -> DPK engine. Both `sd pack` (pending branch) and
 * `sd shelf save` serializes an opened CL into the same archive format here so there
 * is one encoder, one facet layout, and one round-trip contract across the two
 * front doors. The submitted-CL branch of pack stays in pack.ts because it
 * reads from git history rather than the pending workspace.
 */

export interface BuiltArchive {
  manifestText: string;
  entries: DpkEntry[];
  records: PackRecord[];
  pending: PendingState;
}

/**
 * Build the DPK manifest text and facet entries for a pending CL, or their union
 * when cl is undefined. Returns an
 * empty record set when the CL owns no files so callers decide whether an empty
 * CL is an error. Reads HEAD blobs and working-tree bytes only; never mutates
 * the worktree or the workspace.
 */
export async function buildPendingArchive(
  workspaceDir: string,
  wtName: string,
  repoRoot: string,
  cl: string | undefined,
  opLabel = "pack",
  preparedOwnership?: ReadonlyMap<string, OwnershipResolution>,
): Promise<BuiltArchive> {
  const records: PackRecord[] = [];
  const entries: DpkEntry[] = [];
  // An interrupted pull may have left a durable carry journal with carried work
  // not yet recorded; serializing now would ship the rebased base over the
  // user's in-flight edit. Fail closed until `sd pull` recovers it.
  assertNoCarryJournal(workspaceDir, wtName, opLabel.startsWith("shelf") ? "saving shelf" : "packing");
  // Read pending ONCE and use the same snapshot for the conflict gate, the
  // record collection, and the description. buildPendingArchive runs under the
  // WORKSPACE lock, but a concurrent `sd assign`/`sd chunk` takes the WORKTREE
  // lock, not WORKSPACE, so it can mutate pending.json mid-pack. Re-reading pending
  // between the gate and collection would let such a command move a conflicted
  // path into the target CL after the gate passed, and we would stream its
  // marker file. One snapshot makes the gate and the collection agree.
  const pending = readPending(workspaceDir, wtName);
  // A carried conflict is unresolved work whose authoritative state lives in
  // conflicts.json, not the worktree. Serializing the worktree bytes alone would
  // ship a degraded marker-only artifact and silently drop the structured
  // base/ours/theirs sides, so the receiver could never reconstruct the conflict.
  // Refuse until the conflict is resolved. By design soda never packs or shelves
  // an unresolved conflict; resolve it where it arose. This is the single
  // chokepoint both `sd pack` (pending branch) and `sd shelf save` funnel through.
  const carried = readConflicts(workspaceDir, wtName).conflicts;
  if (carried.length > 0) {
    const conflictedPaths = new Set(carried.map((c) => c.path));
    const clFiles = cl === undefined
      ? Object.values(pending.changelists).flatMap((change) => change.files)
      : pending.changelists[cl]?.files ?? [];
    const blocked = clFiles
      .map((f) => depotToRepoRel(f.depotPath))
      .filter((rel, index, paths) => conflictedPaths.has(rel) && paths.indexOf(rel) === index);
    if (blocked.length > 0) {
      const many = blocked.length > 1;
      throw new SodaError({
        sdMessage: `soda: cannot ${opLabel} ${cl === undefined ? "all pending changelists" : `change ${cl}`}; unresolved carried conflict in ${blocked.join(", ")}.`,
        hint:
          `Edit ${many ? "each file" : "the file"} to remove the <<<<<<< / ======= / >>>>>>> markers, ` +
          `then run 'sd resolve ${blocked[0]}'${many ? " for each path" : ""} to clear it, then re-run ${opLabel}. ` +
          `'sd conflicts' lists every carried conflict.`,
      });
    }
  }
  const selectedFiles = cl === undefined
    ? Object.values(pending.changelists).flatMap((change) => change.files)
    : pending.changelists[cl]?.files ?? [];
  if (cl !== undefined) {
    assertResolvedChunkOwnership(repoRoot, pending, selectedFiles, cl);
  }
  collectPendingRecords(pending, repoRoot, cl, records, entries, preparedOwnership);
  if (records.length === 0) {
    return { manifestText: "", entries: [], records: [], pending };
  }
  const changelist = cl === undefined ? undefined : pending.changelists[cl];
  const description = changelist?.description ?? (cl === undefined ? "Pack of all pending changelists" : `Pack of changelist ${cl}`);
  const meta = await buildMeta(repoRoot, description, workspaceDir);
  const blobFormPaths = cl === undefined ? [] : records
    .filter((record) => record.action === "edit" && record.type === "text" && pending.ownership?.[record.depotSpec] !== undefined)
    .map((record) => record.depotSpec);
  if (blobFormPaths.length > 0) {
    // Projected facets are cleaned blobs. File-backed facets retain exact worktree bytes.
    meta.provenance = { ...meta.provenance, BlobFormChangedPaths: JSON.stringify(blobFormPaths) };
  }
  const submitBlock = changelist?.blocks?.find((block) => block.op === "submit");
  if (submitBlock) {
    meta.provenance = {
      ...meta.provenance,
      BlockedOperations: "submit",
    };
    if (submitBlock.reason) {
      meta.provenance.BlockSubmitReason = submitBlock.reason;
    }
  }
  return { manifestText: encodeManifest(meta, records), entries, records, pending };
}

function collectPendingRecords(
  pending: PendingState,
  repoRoot: string,
  cl: string | undefined,
  records: PackRecord[],
  entries: DpkEntry[],
  preparedOwnership?: ReadonlyMap<string, OwnershipResolution>,
): void {
  const files = cl === undefined
    ? [...new Map(Object.values(pending.changelists).flatMap((change) => change.files).map((file) => [file.depotPath, file])).values()]
    : pending.changelists[cl]?.files ?? [];
  // Pack in lexicographic depot order so the output is deterministic
  // and round-trip tests can assert byte equality.
  const sorted = [...files].sort((a, b) => a.depotPath.localeCompare(b.depotPath));
  let seq = 0;
  for (const f of sorted) {
    // The union owns every chunk, so its changed facet is the complete worktree file.
    const split = cl !== undefined && pending.ownership?.[f.depotPath] !== undefined;
    pushRecordFromOpenedFile(seq, f, repoRoot, cl ?? DEFAULT_CL, split, records, entries, preparedOwnership?.get(f.depotPath));
    seq++;
  }
}

function pushRecordFromOpenedFile(
  seq: number,
  f: OpenedFile,
  repoRoot: string,
  cl: string,
  split: boolean,
  records: PackRecord[],
  entries: DpkEntry[],
  preparedOwnership?: OwnershipResolution,
): void {
  const action = toPackAction(f.action);
  // Re-derive the real content type from disk for anything with a worktree
  // file. Auto-discovery may have typed a large add batch by extension only for
  // speed, so trusting the stored type here could pack a binary file as text
  // and corrupt it on apply. A delete has no worktree file; keep its stored type.
  const resolvedType = action === "delete" ? f.type : resolveFileType(f.workspacePath);
  const type = resolvedType === "binary" ? "binary" : "text";
  const baseRev = action === "add" ? 0 : 1;

  let ocd: string;
  switch (action) {
    case "add": ocd = "_c_"; break;
    case "edit": ocd = "oc_"; break;
    case "delete": ocd = type === "binary" ? "___" : "o__"; break;
    default:
      throw new SodaError({ sdMessage: `soda: pack does not support action "${f.action}".` });
  }

  const record: PackRecord = {
    seqno: seq,
    action,
    type,
    ocd,
    depotSpec: f.depotPath,
    baseRev,
    mappedSpec: f.depotPath,
  };
  records.push(record);

  const stem = facetStem(seq, f.depotPath, baseRev);
  const names = facetNames(stem);

  // For pending CL the orig blob is what HEAD currently has on disk
  // for this path. For non-delete, the changed blob is the current
  // working tree bytes. Read both raw so we never normalize encodings.
  if (ocd.charAt(0) === "o") {
    const orig = readHeadBlobBuf(f.workspacePath, repoRoot);
    if (orig === null) {
      throw new SodaError({
        sdMessage: `${f.depotPath} - cannot read HEAD blob for orig facet (file not in HEAD?).`,
      });
    }
    entries.push({ name: names.orig, data: orig });
  }
  if (ocd.charAt(1) === "c") {
    if (!fs.existsSync(f.workspacePath)) {
      throw new SodaError({
        sdMessage: `${f.depotPath} - working file is missing; cannot pack changed facet.`,
      });
    }
    // The changed facet equals the worktree file on disk EXCEPT for a text edit
    // that splits its changes across changelists: there the CL's facet is a
    // synthesized blob (HEAD + only this CL's chunks). Stream the file-equal
    // case straight from disk so a large add/edit never materializes as a full
    // Buffer; only the synthesized case is buffered.
    const synthesized = action === "edit" && type === "text" && split;
    if (synthesized) {
      // The chunk ranges being rebuilt are recorded against the checkout form,
      // so the rebuild runs in that form and its result is cleaned back for the
      // archive. Rebuilding against a raw blob pre-image mis-segments the file
      // wherever eol conversion, LFS or a custom filter applies, and packs
      // content the author never selected.
      const rel = path.relative(repoRoot, f.workspacePath).split(path.sep).join("/");
      const changed = blobForm(repoRoot, rel, projectCheckpointOwnership(preparedOwnership ?? readOwnershipResolution(repoRoot, f.depotPath), cl, "include"));
      entries.push({ name: names.changed, data: changed });
    } else {
      entries.push({ name: names.changed, sourcePath: f.workspacePath });
    }
  }
}

function toPackAction(a: OpenAction): PackAction {
  if (a === "edit" || a === "add" || a === "delete") {
    return a;
  }
  throw new SodaError({ sdMessage: `soda: pack does not support action "${a}".` });
}

function readHeadBlobBuf(absPath: string, repoRoot: string): Buffer | null {
  const rel = path.relative(repoRoot, absPath).split(path.sep).join("/");
  const r = pal.objects.showBlob(`HEAD:${rel}`, repoRoot);
  if (r.status !== 0) {
    return null;
  }
  return r.stdout;
}

export async function buildMeta(repoRoot: string, description: string, workspaceDir?: string): Promise<PackMeta> {
  const resolver = new ConfigResolver({ repoRoot, workspaceDir });
  const user = resolver.resolve("user.name")?.value ?? "soda";
  const client = resolver.resolve("pack.client")?.value ?? "SODA-CLIENT";
  return {
    versionRead: SODA_WRITE_VERSION,
    port: "soda:0",
    user,
    client,
    datime: Math.floor(Date.now() / 1000),
    description,
  };
}
