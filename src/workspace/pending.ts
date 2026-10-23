import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { readHeadWorktreeForm } from "../chunks/reconstruct.js";
import { chunkViews, dropAllAssignmentsForCls } from "../chunks/ownership.js";
import { withLock } from "./locks.js";
import { ensureDir, pendingPath, statePath, worktreeDir } from "./paths.js";
import { DEFAULT_CL, looksLikeCommitSha } from "../domain/types.js";
import { invalidPendingClName } from "../errors.js";
import type { OpenedFile, PendingChangelist, PendingState, WorkspaceState } from "../domain/types.js";

const EMPTY_PENDING: PendingState = {
  version: 2,
  changelists: {
    [DEFAULT_CL]: {
      description: "<created by soda; use 'sd change' to add description>",
      files: [],
      createdAt: new Date(0).toISOString(),
      updatedAt: new Date(0).toISOString(),
    },
  },
};

const EMPTY_STATE: WorkspaceState = {
  version: 1,
  lastKnownHEAD: null,
  lastReconcileAt: null,
};

export function readJsonStrict<T>(p: string, fallback: T): T {
  if (!fs.existsSync(p)) {
    return fallback;
  }
  let text: string;
  try {
    text = fs.readFileSync(p, "utf8");
  } catch (err) {
    throw new Error(
      `workspace file ${p} could not be read: ${(/* SAFETY: asserted as Error. */ err as Error).message}. ` +
        `Investigate before re-running; soda will not silently reset your pending state.`,
    );
  }
  try {
    return /* SAFETY: asserted as T. */ JSON.parse(text) as T;
  } catch (err) {
    throw new Error(
      `workspace file ${p} is corrupt (${(/* SAFETY: asserted as Error. */ err as Error).message}). ` +
        `Restore from backup or delete the file manually to reset; ` +
        `soda will not silently overwrite it.`,
    );
  }
}

/**
 * Lenient read used for workspace files that are bookkeeping caches (e.g.
 * state.json's lastKnownHEAD). If the file is corrupt we WARN to stderr and
 * fall back to the empty default — losing one reconcile bookmark is a small
 * cost compared to a user-facing crash on a derivable cache.
 *
 * Never use this for user-owned state (pending changelists, shelves): those
 * must fail loud.
 */
function readJsonLenient<T>(p: string, fallback: T): T {
  if (!fs.existsSync(p)) {
    return fallback;
  }
  try {
    return /* SAFETY: asserted as T. */ JSON.parse(fs.readFileSync(p, "utf8")) as T;
  } catch (err) {
    process.stderr.write(
      `warning: workspace cache ${p} unreadable (${(/* SAFETY: asserted as Error. */ err as Error).message}); rebuilding.\n`,
    );
    return fallback;
  }
}

export function writeJsonAtomic<TUnparsed>(p: string, value: TUnparsed): void {
  ensureDir(path.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

export function readPending(workspaceDir: string, wtName: string): PendingState {
  const p = pendingPath(workspaceDir, wtName);
  return readJsonStrict<PendingState>(p, structuredClone(EMPTY_PENDING));
}

export interface PendingStaleOpenedDiagnostic {
  kind: "stale-opened";
  cl: string;
  depotPath: string;
  path: string;
  haveRev: string | null;
  issue: "missing-have-rev" | "invalid-have-rev";
  repairHint: string;
}

export function readPendingStaleOpenedDiagnostics(pending: PendingState, repoRoot: string): PendingStaleOpenedDiagnostic[] {
  const diagnostics: PendingStaleOpenedDiagnostic[] = [];
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const file of ch.files) {
      if (file.auto === true) {
        continue;
      }
      const issue = diagnosePendingHaveRev(file.haveRev);
      if (!issue) {
        continue;
      }
      const pathRel = path.relative(repoRoot, file.workspacePath).split(path.sep).join("/");
      diagnostics.push({
        kind: "stale-opened",
        cl,
        depotPath: file.depotPath,
        path: pathRel,
        haveRev: file.haveRev ?? null,
        issue,
        repairHint: issue === "missing-have-rev"
          ? "Repair this opened record by assigning it with sd assign -c <cl> <path> or restoring a valid have-revision."
          : "Repair this opened record by assigning it with sd assign -c <cl> <path> or restoring a valid have-revision (head or a blob id).",
      });
    }
  }
  return diagnostics.sort((left, right) => left.cl.localeCompare(right.cl) || left.path.localeCompare(right.path));
}

function diagnosePendingHaveRev(haveRev: string | undefined): PendingStaleOpenedDiagnostic["issue"] | null {
  if (haveRev === undefined || haveRev === null || haveRev === "") {
    return "missing-have-rev";
  }
  if (haveRev === "0" || haveRev === "head" || isBlobId(haveRev)) {
    return null;
  }
  return "invalid-have-rev";
}

function isBlobId(value: string): boolean {
  return /^[0-9a-f]{40}$/.test(value) || /^[0-9a-f]{64}$/.test(value);
}

export function readState(workspaceDir: string, wtName: string): WorkspaceState {
  return readJsonLenient<WorkspaceState>(statePath(workspaceDir, wtName), structuredClone(EMPTY_STATE));
}

export async function mutatePending(
  workspaceDir: string,
  wtName: string,
  fn: (state: PendingState) => PendingState | void | Promise<PendingState | void>,
): Promise<PendingState> {
  return withLock(worktreeDir(workspaceDir, wtName), async () => {
    const cur = readPending(workspaceDir, wtName);
    const next = (await fn(cur)) ?? cur;
    writeJsonAtomic(pendingPath(workspaceDir, wtName), next);
    return next;
  });
}

/**
 * Variant of mutatePending that skips the disk write when the mutation
 * callback reports nothing changed. Used by auto-discovery so a run with
 * no detected drift costs zero IO.
 */
export async function mutatePendingIfChanged(
  workspaceDir: string,
  wtName: string,
  fn: (state: PendingState) => boolean,
): Promise<PendingState> {
  return withLock(worktreeDir(workspaceDir, wtName), async () => {
    const cur = readPending(workspaceDir, wtName);
    const changed = fn(cur);
    if (changed) {
      writeJsonAtomic(pendingPath(workspaceDir, wtName), cur);
    }
    return cur;
  });
}

export async function mutateState(
  workspaceDir: string,
  wtName: string,
  fn: (state: WorkspaceState) => WorkspaceState | void,
): Promise<WorkspaceState> {
  return withLock(worktreeDir(workspaceDir, wtName), async () => {
    const cur = readState(workspaceDir, wtName);
    const next = fn(cur) ?? cur;
    writeJsonAtomic(statePath(workspaceDir, wtName), next);
    return next;
  });
}

/**
 * Look up which CL a given workspace path is opened in, if any.
 * Returns null if not opened.
 */
export function findOpenedFile(
  pending: PendingState,
  workspacePath: string,
): { cl: string; file: OpenedFile } | null {
  const normalized = normalizePath(workspacePath);
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const file of ch.files) {
      if (normalizePath(file.workspacePath) === normalized) {
        return { cl, file };
      }
    }
  }
  return null;
}

export function fileVisibleForChangelist(
  pending: PendingState,
  repoRoot: string,
  cl: string,
  file: Pick<OpenedFile, "workspacePath" | "depotPath" | "action" | "type">,
): boolean {
  const assignments = pending.chunkOwnership?.[file.depotPath];
  if (!assignments || assignments.length === 0) {
    return true;
  }
  if (file.action !== "edit" || file.type !== "text") {
    return true;
  }
  if (!fs.existsSync(file.workspacePath)) {
    return true;
  }
  const rel = path.relative(repoRoot, file.workspacePath).split(path.sep).join("/");
  // Chunk ownership records line ranges against the checkout form, and the
  // worktree bytes below are in that form too. Reading HEAD in raw blob form
  // makes every line look changed on an autocrlf, LFS, or smudge-filter repo,
  // so no recorded chunk matches and the file wrongly reports no visible chunks
  // for its own changelist.
  const headBytes = readHeadWorktreeForm(repoRoot, rel);
  if (headBytes === null || headBytes === undefined) {
    return true;
  }
  const workBytes = fs.readFileSync(file.workspacePath);
  const views = chunkViews(headBytes, workBytes, assignments, DEFAULT_CL);
  return views.some((view) => view.cl === cl);
}

export function fileHasVisibleChunksForChangelist(
  pending: PendingState,
  repoRoot: string,
  cl: string,
  file: Pick<OpenedFile, "workspacePath" | "depotPath" | "action" | "type">,
): boolean {
  const assignments = pending.chunkOwnership?.[file.depotPath];
  if (!assignments || assignments.length === 0) {
    return false;
  }
  return fileVisibleForChangelist(pending, repoRoot, cl, file);
}

export function pendingRecordBlocksDefaultDiscovery(
  pending: PendingState,
  repoRoot: string,
  cl: string,
  file: Pick<OpenedFile, "workspacePath" | "depotPath" | "action" | "type">,
): boolean {
  if (cl === DEFAULT_CL) {
    return true;
  }
  return file.action !== "edit" ||
    file.type !== "text" ||
    !fileHasVisibleChunksForChangelist(pending, repoRoot, DEFAULT_CL, file);
}

export function normalizePath(p: string): string {
  // Unicode NFC so café (NFC) and café (NFD) compare equal. Case-insensitive
  // on Windows; case-sensitive elsewhere. Always forward-slash.
  const canonical = p.split("\\").join("/").normalize("NFC");
  return process.platform === "win32" ? canonical.toLowerCase() : canonical;
}

export function pruneEmptyNamedChangelists(pending: PendingState): void {
  const toDelete = Object.entries(pending.changelists)
    .filter(([cl, ch]) => cl !== DEFAULT_CL && ch.files.length === 0)
    .map(([cl]) => cl);
  const deleted = new Set(toDelete);
  for (const cl of toDelete) {
    delete pending.changelists[cl];
  }
  dropAllAssignmentsForCls(pending.chunkOwnership, deleted);
}

export function drainPendingChangelist(pending: PendingState, cl: string, depotPaths: Iterable<string>): void {
  const ch = pending.changelists[cl];
  if (!ch) {
    return;
  }
  const remove = new Set(depotPaths);
  const before = ch.files.length;
  ch.files = ch.files.filter((file) => !remove.has(file.depotPath));
  if (ch.files.length !== before) {
    ch.updatedAt = new Date().toISOString();
  }
  pruneEmptyNamedChangelists(pending);
}

export function ensureChangelist(pending: PendingState, cl: string): PendingChangelist {
  // Structural invariant: a pending CL can never be commit-sha shaped, or it
  // would collide with a submitted change id in the namespace pack/apply treat
  // as disjoint. This is the single chokepoint every mint path flows through,
  // so the guard here holds even if a future caller forgets the boundary check.
  if (looksLikeCommitSha(cl)) {
    throw invalidPendingClName(cl);
  }
  if (!pending.changelists[cl]) {
    const now = new Date().toISOString();
    pending.changelists[cl] = {
      description: "",
      files: [],
      createdAt: now,
      updatedAt: now,
    };
  }
  return pending.changelists[cl];
}
