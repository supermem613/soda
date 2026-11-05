import { fs } from "../platform/hostFs.js";
import path from "node:path";

import { lookupBlobsAtBatch, hashObjectForPathNoWrite } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { readPending, mutatePendingIfChanged, normalizePath, pruneEmptyNamedChangelists } from "../workspace/pending.js";
import { isLockHeld, SUBMIT_LOCK_STALE_MS } from "../workspace/locks.js";
import { submitAtomicDir } from "../workspace/paths.js";
import type { OpenedFile, PendingState } from "../domain/types.js";
import type { OwnershipCheckpoint } from "../chunks/checkpoint.js";
import { worktreeForm } from "../git/materialize.js";
import { SodaError } from "../errors.js";

export interface StaleOpenedRecord {
  clName: string;
  workspacePath: string;
  depotPath: string;
  action: OpenedFile["action"];
  haveRev: string | undefined;
}

export interface StaleOpenedAudit {
  safe: StaleOpenedRecord[];
  unsafe: StaleOpenedRecord[];
}

export interface StaleOpenedRepairResult {
  removed: StaleOpenedRecord[];
  retained: StaleOpenedRecord[];
}

export interface SidecarOpenedRecord {
  clName: string;
  workspacePath: string;
  depotPath: string;
  action: OpenedFile["action"];
}

export interface SidecarOpenedAudit {
  records: SidecarOpenedRecord[];
}

export interface SidecarOpenedRepairResult {
  removed: SidecarOpenedRecord[];
}

/**
 * Pending records whose workspace path is inside the repository soda workspace
 * (`.sd`). Those paths are soda-owned state, not user worktree files. Doctor
 * drops the pending entries and leaves the on-disk bytes alone.
 */
export function isInsideRepoWorkspace(absPath: string, workspaceDir: string): boolean {
  const root = path.resolve(workspaceDir);
  const target = path.resolve(absPath);
  const rel = path.relative(root, target).split("\\").join("/");
  return rel === "" || (rel !== ".." && !rel.startsWith("../") && !path.isAbsolute(rel));
}

function toSidecarOpenedRecord(clName: string, f: OpenedFile): SidecarOpenedRecord {
  return {
    clName,
    workspacePath: f.workspacePath,
    depotPath: f.depotPath,
    action: f.action,
  };
}

export function auditSidecarOpened(
  workspaceDir: string,
  wtName: string,
): SidecarOpenedAudit {
  const state = readPending(workspaceDir, wtName);
  const records: SidecarOpenedRecord[] = [];
  for (const [clName, ch] of Object.entries(state.changelists)) {
    for (const f of ch.files) {
      if (isInsideRepoWorkspace(f.workspacePath, workspaceDir)) {
        records.push(toSidecarOpenedRecord(clName, f));
      }
    }
  }
  return { records };
}

export async function repairSidecarOpened(
  workspaceDir: string,
  wtName: string,
): Promise<SidecarOpenedRepairResult> {
  const result: SidecarOpenedRepairResult = { removed: [] };
  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    let changed = false;
    const now = new Date().toISOString();
    const beforeClCount = Object.keys(state.changelists).length;
    for (const [clName, ch] of Object.entries(state.changelists)) {
      const before = ch.files.length;
      ch.files = ch.files.filter((f) => {
        if (!isInsideRepoWorkspace(f.workspacePath, workspaceDir)) {
          return true;
        }
        if (state.ownership?.[f.depotPath] !== undefined) {
          return true;
        }
        result.removed.push(toSidecarOpenedRecord(clName, f));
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

/**
 * Self-heal: retire opened entries whose pending change is already fully
 * reflected in HEAD. This recovers the workspace after a change lands in git
 * without soda's normal cleanup running, most importantly when `sd submit`
 * crashes between its durable commit and its post-lock pending cleanup. The
 * commit is in HEAD but the changelist still lists the files, so `sd opened`
 * would otherwise report phantom opened files against a clean working tree.
 *
 * Runs on every command rather than only when reconcile reports drift: a
 * crashed submit can leave HEAD already advanced AND lastKnownHEAD already
 * caught up by an intervening command, so a one-shot drift signal would let the
 * phantom settle permanently. The common clean-workspace path is short-circuited
 * before any lock or git spawn, and a file is only hashed when the cheap HEAD
 * blob comparison already marks it a candidate, so the steady-state cost stays
 * close to the auto-discovery pass that already runs.
 *
 * Only entries that are PROVABLY consumed are dropped, so a file the user is
 * still working on is never silently lost:
 *  - delete: the path is no longer in HEAD.
 *  - add:    the path is now tracked at HEAD and the worktree matches it.
 *  - edit:   the worktree matches HEAD AND the recorded have-position is a real
 *            blob id that differs from the current HEAD blob, i.e. HEAD advanced
 *            past what the edit was opened against. An edit whose have-position
 *            still equals HEAD is an opened-but-unchanged file and is preserved,
 *            which keeps the `git restore` survival contract intact.
 */
export async function retireConsumedOpened(
  workspaceDir: string,
  wtName: string,
  repoRoot: string,
  workspacePaths?: string[],
): Promise<StaleOpenedRepairResult> {
  return repairStaleOpened(workspaceDir, wtName, repoRoot, workspacePaths);
}

export async function auditStaleOpened(
  workspaceDir: string,
  wtName: string,
  repoRoot: string,
): Promise<StaleOpenedAudit> {
  const state = readPending(workspaceDir, wtName);
  if (!hasAnyFiles(state)) {
    return { safe: [], unsafe: [] };
  }
  const rels = collectRels(state, repoRoot);
  if (rels.size === 0) {
    return { safe: [], unsafe: [] };
  }
  const headSha = readHeadDirect(repoRoot).sha;
  const headBlobs = headSha
    ? lookupBlobsAtBatch(headSha, [...rels.values()], repoRoot)
    : new Map<string, string | null>();

  const safe: StaleOpenedRecord[] = [];
  const unsafe: StaleOpenedRecord[] = [];
  for (const [clName, ch] of Object.entries(state.changelists)) {
    for (const f of ch.files) {
      const rel = rels.get(f.workspacePath);
      if (rel === undefined) {
        continue;
      }
      const headBlobSha = headBlobs.get(rel) ?? null;
      const record = toStaleOpenedRecord(clName, f);
      const checkpoint = state.ownership?.[f.depotPath];
      if (checkpoint === undefined ? isConsumedByHead(f, rel, headBlobSha, repoRoot)
        : isCheckpointConsumed(f, checkpoint, rel, headBlobSha, repoRoot)) {
        safe.push(record);
      } else {
        unsafe.push(record);
      }
    }
  }
  return { safe, unsafe };
}

export async function repairStaleOpened(
  workspaceDir: string,
  wtName: string,
  repoRoot: string,
  workspacePaths?: string[],
): Promise<StaleOpenedRepairResult> {
  const result: StaleOpenedRepairResult = { removed: [], retained: [] };
  const scope = workspacePaths
    ? new Set(workspacePaths.map((workspacePath) => normalizePath(workspacePath)))
    : undefined;
  if (scope?.size === 0) {
    return result;
  }

  // Cheap short-circuit: nothing opened means nothing to heal. Avoids the
  // workspace lock and the HEAD blob lookup on every clean invocation.
  if (!hasAnyFiles(readPending(workspaceDir, wtName))) {
    return result;
  }

  // A submit in flight owns its own files' cleanup, so defer rather than racing
  // its post-commit window. Once that submit ends, or crashes and its lock goes
  // stale, the next command heals what it left behind. Probe with submit's own
  // wider stale window so a long live submit is never misread as crashed.
  if (await isLockHeld(submitAtomicDir(workspaceDir, wtName), SUBMIT_LOCK_STALE_MS)) {
    return result;
  }

  const headSha = readHeadDirect(repoRoot).sha;

  await mutatePendingIfChanged(workspaceDir, wtName, (state) => {
    const rels = collectRels(state, repoRoot, scope);
    if (rels.size === 0) {
      return false;
    }
    const headBlobs = headSha
      ? lookupBlobsAtBatch(headSha, [...rels.values()], repoRoot)
      : new Map<string, string | null>();

    let changed = false;
    const now = new Date().toISOString();
    const beforeClCount = Object.keys(state.changelists).length;
    for (const [clName, ch] of Object.entries(state.changelists)) {
      const before = ch.files.length;
      const retained: StaleOpenedRecord[] = [];
      ch.files = ch.files.filter((f) => {
        if (scope && !scope.has(normalizePath(f.workspacePath))) {
          return true;
        }
        const rel = rels.get(f.workspacePath);
        if (rel === undefined) {
          retained.push(toStaleOpenedRecord(clName, f));
          return true;
        }
        const headBlobSha = headBlobs.get(rel) ?? null;
        const checkpoint = state.ownership?.[f.depotPath];
        const consumed = checkpoint === undefined ? isConsumedByHead(f, rel, headBlobSha, repoRoot)
          : isCheckpointConsumed(f, checkpoint, rel, headBlobSha, repoRoot);
        if (!consumed) {
          retained.push(toStaleOpenedRecord(clName, f));
          return true;
        }
        result.removed.push(toStaleOpenedRecord(clName, f));
        return false;
      });
      if (ch.files.length !== before) {
        ch.updatedAt = now;
        changed = true;
      }
      // `push(...retained)` spreads every record as a call argument. V8 throws
      // RangeError: Maximum call stack size exceeded at ~1e5 args. Measured
      // live: 146,781 opened records overflowed here during `sd sidequest start`.
      for (const rec of retained) {
        result.retained.push(rec);
      }
    }
    for (const removed of result.removed) {
      const file = { workspacePath: removed.workspacePath, action: removed.action, type: "text" };
      const checkpoint = state.ownership?.[removed.depotPath];
      const rel = rels.get(removed.workspacePath);
      if (checkpoint !== undefined && (rel === undefined ||
        !isCheckpointConsumed(file, checkpoint, rel, headBlobs.get(rel) ?? null, repoRoot))) {
        throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: "Work changed before consumed ownership cleanup." });
      }
    }
    if (readHeadDirect(repoRoot).sha !== headSha) {
      throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: "HEAD changed before consumed ownership cleanup." });
    }
    for (const removed of result.removed) {
      if (state.ownership !== undefined) {
        delete state.ownership[removed.depotPath];
      }
    }
    if (state.ownership !== undefined && Object.keys(state.ownership).length === 0) {
      delete state.ownership;
    }
    pruneEmptyNamedChangelists(state);
    return changed || Object.keys(state.changelists).length !== beforeClCount;
  });

  return result;
}

function toStaleOpenedRecord(clName: string, f: OpenedFile): StaleOpenedRecord {
  return {
    clName,
    workspacePath: f.workspacePath,
    depotPath: f.depotPath,
    action: f.action,
    haveRev: f.haveRev,
  };
}

function hasAnyFiles(state: PendingState): boolean {
  return Object.values(state.changelists).some((ch) => ch.files.length > 0);
}

function collectRels(
  state: PendingState,
  repoRoot: string,
  scope?: ReadonlySet<string>,
): Map<string, string> {
  const rels = new Map<string, string>();
  for (const ch of Object.values(state.changelists)) {
    for (const f of ch.files) {
      if (scope && !scope.has(normalizePath(f.workspacePath))) {
        continue;
      }
      if (rels.has(f.workspacePath)) {
        continue;
      }
      const rel = path.relative(repoRoot, f.workspacePath).split("\\").join("/");
      if (rel === "" || rel.startsWith("..")) {
        continue;
      }
      rels.set(f.workspacePath, rel);
    }
  }
  return rels;
}

function isConsumedByHead(
  f: OpenedFile,
  rel: string,
  headBlobSha: string | null,
  repoRoot: string,
): boolean {
  if (f.action === "delete") {
    return headBlobSha === null;
  }
  if (headBlobSha === null || !isRegularFile(f.workspacePath)) {
    return false;
  }
  if (f.action === "edit") {
    // A non-blob have-position (e.g. an apply-origin "head"/"0" sentinel) is not
    // proof that HEAD advanced past this edit, so leave it open.
    if (!isBlobId(f.haveRev) || f.haveRev === headBlobSha) {
      return false;
    }
  }
  return worktreeBlob(f.workspacePath, rel, repoRoot) === headBlobSha;
}

function isCheckpointConsumed(
  file: Pick<OpenedFile, "workspacePath" | "action" | "type">,
  checkpoint: OwnershipCheckpoint,
  rel: string,
  headBlob: string | null,
  repoRoot: string,
): boolean {
  if (checkpoint.kind !== "text" || file.action !== "edit" || file.type !== "text" || headBlob === null ||
    checkpoint.baseIdentity.blob === headBlob || !isRegularFile(file.workspacePath)) {
    return false;
  }
  const postImage = Buffer.from(checkpoint.work, "base64");
  return fs.readFileSync(file.workspacePath).equals(postImage) &&
    worktreeForm(repoRoot, rel, { blobSha: headBlob }).equals(postImage);
}

function worktreeBlob(absPath: string, rel: string, repoRoot: string): string {
  return hashObjectForPathNoWrite(fs.readFileSync(absPath), repoRoot, rel);
}

function isRegularFile(absPath: string): boolean {
  try {
    return fs.lstatSync(absPath).isFile();
  } catch {
    return false;
  }
}

function isBlobId(value: string): boolean {
  return /^[0-9a-f]{40}$/.test(value) || /^[0-9a-f]{64}$/.test(value);
}
