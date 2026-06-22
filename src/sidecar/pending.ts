import fs from "node:fs";
import path from "node:path";
import { withLock } from "./locks.js";
import { ensureDir, pendingPath, statePath, worktreeDir } from "./paths.js";
import { DEFAULT_CL, looksLikeCommitSha } from "../domain/types.js";
import { invalidPendingClName } from "../errors.js";
import type { OpenedFile, PendingChangelist, PendingState, SidecarState } from "../domain/types.js";

const EMPTY_PENDING: PendingState = {
  version: 1,
  changelists: {
    [DEFAULT_CL]: {
      description: "<created by soda; use 'sd change' to add description>",
      files: [],
      createdAt: new Date(0).toISOString(),
      updatedAt: new Date(0).toISOString(),
    },
  },
};

const EMPTY_STATE: SidecarState = {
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
      `sidecar file ${p} could not be read: ${(err as Error).message}. ` +
        `Investigate before re-running; soda will not silently reset your pending state.`,
    );
  }
  try {
    return JSON.parse(text) as T;
  } catch (err) {
    throw new Error(
      `sidecar file ${p} is corrupt (${(err as Error).message}). ` +
        `Restore from backup or delete the file manually to reset; ` +
        `soda will not silently overwrite it.`,
    );
  }
}

/**
 * Lenient read used for sidecar files that are bookkeeping caches (e.g.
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
    return JSON.parse(fs.readFileSync(p, "utf8")) as T;
  } catch (err) {
    process.stderr.write(
      `warning: sidecar cache ${p} unreadable (${(err as Error).message}); rebuilding.\n`,
    );
    return fallback;
  }
}

export function writeJsonAtomic(p: string, value: unknown): void {
  ensureDir(path.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

export function readPending(sidecarDir: string, wtName: string): PendingState {
  return readJsonStrict<PendingState>(pendingPath(sidecarDir, wtName), structuredClone(EMPTY_PENDING));
}

export function readState(sidecarDir: string, wtName: string): SidecarState {
  return readJsonLenient<SidecarState>(statePath(sidecarDir, wtName), structuredClone(EMPTY_STATE));
}

export async function mutatePending(
  sidecarDir: string,
  wtName: string,
  fn: (state: PendingState) => PendingState | void,
): Promise<PendingState> {
  return withLock(worktreeDir(sidecarDir, wtName), async () => {
    const cur = readPending(sidecarDir, wtName);
    const next = fn(cur) ?? cur;
    writeJsonAtomic(pendingPath(sidecarDir, wtName), next);
    return next;
  });
}

/**
 * Variant of mutatePending that skips the disk write when the mutation
 * callback reports nothing changed. Used by auto-discovery so a run with
 * no detected drift costs zero IO.
 */
export async function mutatePendingIfChanged(
  sidecarDir: string,
  wtName: string,
  fn: (state: PendingState) => boolean,
): Promise<PendingState> {
  return withLock(worktreeDir(sidecarDir, wtName), async () => {
    const cur = readPending(sidecarDir, wtName);
    const changed = fn(cur);
    if (changed) {
      writeJsonAtomic(pendingPath(sidecarDir, wtName), cur);
    }
    return cur;
  });
}

export async function mutateState(
  sidecarDir: string,
  wtName: string,
  fn: (state: SidecarState) => SidecarState | void,
): Promise<SidecarState> {
  return withLock(worktreeDir(sidecarDir, wtName), async () => {
    const cur = readState(sidecarDir, wtName);
    const next = fn(cur) ?? cur;
    writeJsonAtomic(statePath(sidecarDir, wtName), next);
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

export function normalizePath(p: string): string {
  // Unicode NFC so café (NFC) and café (NFD) compare equal. Case-insensitive
  // on Windows; case-sensitive elsewhere. Always forward-slash.
  const canonical = p.split("\\").join("/").normalize("NFC");
  return process.platform === "win32" ? canonical.toLowerCase() : canonical;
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
