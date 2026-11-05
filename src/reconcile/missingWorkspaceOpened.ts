import { fs } from "../platform/hostFs.js";
import path from "node:path";

import { depotToRepoRel } from "../domain/depotPath.js";
import type { OpenAction, OpenedFile } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";
import { lookupBlobsAtBatch } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import {
  mutatePendingIfChanged,
  normalizePath,
  pruneEmptyNamedChangelists,
  readPending,
} from "../workspace/pending.js";

export interface MissingWorkspaceOpenedRecord {
  clName: string;
  workspacePath: string;
  depotPath: string;
  repoRel: string;
  action: OpenAction;
  /** How doctor fix treats this record. */
  heal: "drop" | "restore-head";
}

export interface MissingWorkspaceOpenedAudit {
  records: MissingWorkspaceOpenedRecord[];
}

export interface MissingWorkspaceOpenedRepairResult {
  dropped: MissingWorkspaceOpenedRecord[];
  restored: MissingWorkspaceOpenedRecord[];
  retained: MissingWorkspaceOpenedRecord[];
}

/**
 * Pending opens that cannot be submitted because the worktree path is gone.
 * Deletes are excluded: submit expects the path to be absent for delete.
 *
 * Heal policy:
 *  - add missing on disk → drop pending (no payload remains)
 *  - edit missing on disk and absent from HEAD → drop pending (poisoned open)
 *  - edit missing on disk and present in HEAD → restore HEAD bytes so the open
 *    stays consistent without inventing content
 */
export function auditMissingWorkspaceOpened(
  workspaceDir: string,
  wtName: string,
  repoRoot: string,
  opts: { clName?: string } = {},
): MissingWorkspaceOpenedAudit {
  const state = readPending(workspaceDir, wtName);
  const records: MissingWorkspaceOpenedRecord[] = [];

  for (const [clName, ch] of Object.entries(state.changelists)) {
    if (opts.clName && clName !== opts.clName) {
      continue;
    }
    for (const f of ch.files) {
      const base = classifyMissing(clName, f);
      if (base) {
        records.push(base);
      }
    }
  }
  return { records: annotateHeals(records, repoRoot) };
}

/** Cheap submit preflight: no HEAD lookups, only existence checks. */
export function assertNoMissingWorkspaceOpened(files: OpenedFile[]): void {
  const rels: string[] = [];
  for (const f of files) {
    if (f.action === "delete") {
      continue;
    }
    if (pathExists(f.workspacePath)) {
      continue;
    }
    rels.push(depotToRepoRel(f.depotPath));
  }
  if (rels.length === 0) {
    return;
  }
  const many = rels.length > 1;
  throw new SodaError({
    sdMessage: many
      ? `soda: opened file(s) missing from workspace: ${rels.join(", ")}`
      : `soda: opened file missing from workspace: ${rels[0]}`,
    hint: many
      ? `Restore the missing files, or run 'sd doctor fix' to drop ghost opens / restore HEAD for missing edits (${rels.length} paths).`
      : `Restore the file, run 'sd revert ${rels[0]}', or run 'sd doctor fix' to heal missing opened files.`,
  });
}

export async function repairMissingWorkspaceOpened(
  workspaceDir: string,
  wtName: string,
  repoRoot: string,
): Promise<MissingWorkspaceOpenedRepairResult> {
  const result: MissingWorkspaceOpenedRepairResult = {
    dropped: [],
    restored: [],
    retained: [],
  };

  // Classify and heal under the pending lock so a recreated path or replaced
  // open cannot be dropped from a stale pre-lock audit.
  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    const base: MissingWorkspaceOpenedRecord[] = [];
    for (const [clName, ch] of Object.entries(state.changelists)) {
      for (const f of ch.files) {
        const missing = classifyMissing(clName, f);
        if (missing) {
          base.push(missing);
        }
      }
    }
    if (base.length === 0) {
      return false;
    }

    const byKey = new Map(
      annotateHeals(base, repoRoot).map((r) => [
        `${r.clName}\0${normalizePath(r.workspacePath)}`,
        r,
      ]),
    );

    let changed = false;
    const now = new Date().toISOString();
    const beforeClCount = Object.keys(state.changelists).length;

    for (const [clName, ch] of Object.entries(state.changelists)) {
      const before = ch.files.length;
      ch.files = ch.files.filter((f) => {
        const record = byKey.get(`${clName}\0${normalizePath(f.workspacePath)}`);
        if (!record) {
          return true;
        }
        // Re-check existence under the lock before any destructive heal.
        if (pathExists(f.workspacePath)) {
          return true;
        }
        if (state.ownership?.[f.depotPath] !== undefined) {
          result.retained.push(record);
          return true;
        }
        if (record.heal === "restore-head") {
          if (restoreHeadPath(repoRoot, record.repoRel)) {
            result.restored.push(record);
            return true;
          }
          result.retained.push(record);
          return true;
        }
        result.dropped.push(record);
        return false;
      });
      if (ch.files.length !== before) {
        ch.updatedAt = now;
        changed = true;
      }
    }

    pruneEmptyNamedChangelists(state);
    return changed || Object.keys(state.changelists).length !== beforeClCount;
  });

  return result;
}

function classifyMissing(
  clName: string,
  f: OpenedFile,
): MissingWorkspaceOpenedRecord | null {
  if (f.action === "delete") {
    return null;
  }
  if (pathExists(f.workspacePath)) {
    return null;
  }
  return {
    clName,
    workspacePath: f.workspacePath,
    depotPath: f.depotPath,
    repoRel: depotToRepoRel(f.depotPath),
    action: f.action,
    heal: "drop",
  };
}

function annotateHeals(
  records: MissingWorkspaceOpenedRecord[],
  repoRoot: string,
): MissingWorkspaceOpenedRecord[] {
  if (records.length === 0) {
    return records;
  }
  const headSha = readHeadDirect(repoRoot).sha;
  const editRels = records.filter((r) => r.action === "edit").map((r) => r.repoRel);
  const headBlobs = headSha && editRels.length > 0
    ? lookupBlobsAtBatch(headSha, editRels, repoRoot)
    : new Map<string, string | null>();

  return records.map((r) => {
    if (r.action === "edit") {
      const headBlob = headBlobs.get(r.repoRel) ?? null;
      return {
        ...r,
        heal: headBlob ? ("restore-head" as const) : ("drop" as const),
      };
    }
    return { ...r, heal: "drop" as const };
  });
}

function pathExists(absPath: string): boolean {
  try {
    fs.lstatSync(absPath);
    return true;
  } catch (err) {
    // Only treat true absence as missing. Permission and I/O failures must
    // not look like ghost opens or doctor fix will drop live work.
    const code = (/* SAFETY: asserted as NodeJS.ErrnoException. */ err as NodeJS.ErrnoException).code;
    if (code === "ENOENT" || code === "ENOTDIR") {
      return false;
    }
    throw err;
  }
}

function restoreHeadPath(repoRoot: string, rel: string): boolean {
  const restore = pal.worktree.checkoutPath("HEAD", rel, repoRoot);
  return restore.status === 0 && pathExists(path.join(repoRoot, ...rel.split("/")));
}
