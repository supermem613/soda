import { fs } from "../platform/hostFs.js";
import path from "node:path";

import { ensureDir } from "./paths.js";

/**
 * Wrap an async function with proper-lockfile against a directory.
 * Used to serialize all workspace mutations under ~/.sd/.
 * Lock is held against a dedicated `.lock` file inside `dir` so a missing
 * directory doesn't trip up the lock acquisition.
 */
export async function withLock<T>(dir: string, fn: () => Promise<T>): Promise<T> {
  const { default: lockfile } = await import("proper-lockfile");
  ensureDir(dir);
  const lockTarget = path.join(dir, ".lock");
  if (!fs.existsSync(lockTarget)) {
    fs.writeFileSync(lockTarget, "");
  }
  const release = await lockfile.lock(lockTarget, {
    retries: { retries: 50, factor: 1.2, minTimeout: 20, maxTimeout: 200 },
    stale: 30_000,
  });
  try {
    return await fn();
  } finally {
    await release();
  }
}

/**
 * Non-blocking probe of whether a `withLock(dir)` lock is currently held by a
 * live process. Uses the same 30s staleness window as the lock itself, so a
 * lock orphaned by a crashed process reads as free once it goes stale. Returns
 * false when nothing has ever locked `dir`. Never throws; an unreadable lock is
 * treated as not held so a probe can never block a command.
 */
export async function isLockHeld(dir: string): Promise<boolean> {
  const lockTarget = path.join(dir, ".lock");
  if (!fs.existsSync(lockTarget)) {
    return false;
  }
  try {
    const { default: lockfile } = await import("proper-lockfile");
    return await lockfile.check(lockTarget, { stale: 30_000 });
  } catch {
    return false;
  }
}
