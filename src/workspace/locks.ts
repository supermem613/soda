import fs from "node:fs";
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
