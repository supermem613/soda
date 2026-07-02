import { fs, getHostFs } from "../platform/hostFs.js";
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
  const lockOptions = {
    retries: { retries: 50, factor: 1.2, minTimeout: 20, maxTimeout: 200 },
    stale: 30_000,
    // Route lock IO through the active hostFs backend so lock files under a
    // memory-backed sandbox stay in memory. getHostFs() returns the concrete
    // backend (real node:fs in production, the in-memory overlay in e2e) rather
    // than the seam proxy, whose empty target breaks proper-lockfile's
    // non-configurable mtime-precision cache symbol.
    fs: getHostFs(),
  } as unknown as Parameters<typeof lockfile.lock>[1];
  const release = await lockfile.lock(lockTarget, lockOptions);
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
    const checkOptions = { stale: 30_000, fs: getHostFs() } as unknown as Parameters<typeof lockfile.check>[1];
    return await lockfile.check(lockTarget, checkOptions);
  } catch {
    return false;
  }
}
