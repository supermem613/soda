import fs from "node:fs";
import path from "node:path";
import { withLock } from "./locks.js";
import { ensureDir, pendingPath, statePath, worktreeDir } from "./paths.js";
import { DEFAULT_CL } from "../domain/types.js";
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

function readJson<T>(p: string, fallback: T): T {
  try {
    if (!fs.existsSync(p)) {
      return fallback;
    }
    return JSON.parse(fs.readFileSync(p, "utf8")) as T;
  } catch {
    return fallback;
  }
}

function writeJsonAtomic(p: string, value: unknown): void {
  ensureDir(path.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

export function readPending(repoId: string, wtName: string): PendingState {
  return readJson<PendingState>(pendingPath(repoId, wtName), structuredClone(EMPTY_PENDING));
}

export function readState(repoId: string, wtName: string): SidecarState {
  return readJson<SidecarState>(statePath(repoId, wtName), structuredClone(EMPTY_STATE));
}

export async function mutatePending(
  repoId: string,
  wtName: string,
  fn: (state: PendingState) => PendingState | void,
): Promise<PendingState> {
  return withLock(worktreeDir(repoId, wtName), async () => {
    const cur = readPending(repoId, wtName);
    const next = fn(cur) ?? cur;
    writeJsonAtomic(pendingPath(repoId, wtName), next);
    return next;
  });
}

export async function mutateState(
  repoId: string,
  wtName: string,
  fn: (state: SidecarState) => SidecarState | void,
): Promise<SidecarState> {
  return withLock(worktreeDir(repoId, wtName), async () => {
    const cur = readState(repoId, wtName);
    const next = fn(cur) ?? cur;
    writeJsonAtomic(statePath(repoId, wtName), next);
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
  // Case-insensitive on Windows; case-sensitive elsewhere.
  const canonical = p.split("\\").join("/");
  return process.platform === "win32" ? canonical.toLowerCase() : canonical;
}

export function ensureChangelist(pending: PendingState, cl: string): PendingChangelist {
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
