import path from "node:path";
import lockfile from "proper-lockfile";

import { fs, getHostFs } from "../platform/hostFs.js";

const LOCK_STALE_MS = 30_000;

export type UndoLeaseAttempt<T> =
  | { acquired: true; value: T }
  | { acquired: false };

export function withUndoWriterLease<T>(workspaceDir: string, fn: () => T): T {
  const release = acquire(workspaceDir);
  try {
    return fn();
  } finally {
    release();
  }
}

export async function withUndoWriterLeaseAsync<T>(workspaceDir: string, fn: () => Promise<T>): Promise<T> {
  const release = acquire(workspaceDir);
  try {
    return await fn();
  } finally {
    release();
  }
}

export function tryWithUndoWriterLease<T>(workspaceDir: string, fn: () => T): UndoLeaseAttempt<T> {
  let release: (() => void) | null = null;
  try {
    release = acquire(workspaceDir);
  } catch (error) {
    if ((/* SAFETY: asserted as NodeJS.ErrnoException. */ error as NodeJS.ErrnoException).code === "ELOCKED") {
      return { acquired: false };
    }
    throw error;
  }
  try {
    return { acquired: true, value: fn() };
  } finally {
    release();
  }
}

function acquire(workspaceDir: string): () => void {
  const lockDir = path.join(workspaceDir, "journal", "undo", "writer-gc-lease");
  fs.mkdirSync(lockDir, { recursive: true });
  const target = path.join(lockDir, ".lock");
  if (!fs.existsSync(target)) {
    fs.writeFileSync(target, "");
  }
  const options = /* SAFETY: asserted as Parameters<typeof lockfile.lockSync>[1]. */ {
    stale: LOCK_STALE_MS,
    fs: getHostFs(),
  } as Parameters<typeof lockfile.lockSync>[1];
  return lockfile.lockSync(target, options);
}
