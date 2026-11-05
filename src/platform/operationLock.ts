import path from "node:path";
import { randomUUID } from "node:crypto";
import type { HostFs } from "./hostFs.js";

export type OperationLockMode = "shared" | "exclusive";

// Keep the existing lock acquisition policy for ordinary and worker-owned locks.
export const LOCK_RETRIES = { retries: 50, factor: 1.2, minTimeout: 20, maxTimeout: 200 };
export const LOCK_HEARTBEAT_UPDATE_MS = 5000;

class OperationBusyError extends Error {
  readonly code = "ELOCKED";

  constructor(scope: "repository" | "worktree", cause: Error) {
    super(`soda: this ${scope} is busy with another sd operation.`, { cause });
    this.name = "OperationBusyError";
  }
}

export async function acquireOperationLock(
  dir: string,
  mode: OperationLockMode,
  hostFs: HostFs,
  stale: number,
  onCompromised: (error: Error) => void,
  worktree?: string,
): Promise<() => Promise<void>> {
  const { default: lockfile } = await import("proper-lockfile");
  const acquire = async (
    target: string,
    retries: number | typeof LOCK_RETRIES = LOCK_RETRIES,
    scope: "repository" | "worktree" = "repository",
  ) => {
    hostFs.mkdirSync(target, { recursive: true });
    const file = path.join(target, ".lock");
    if (!hostFs.existsSync(file)) {
      hostFs.writeFileSync(file, "");
    }
    const options = {
      fs: hostFs,
      stale,
      update: LOCK_HEARTBEAT_UPDATE_MS,
      retries,
      onCompromised,
    };
    try {
      return await lockfile.lock(file, options);
    } catch (error) {
      if (error instanceof Error && "code" in error && error.code === "ELOCKED") {
        throw new OperationBusyError(scope, error);
      }
      throw error;
    }
  };
  const withAdmission = async (action: () => Promise<void>) => {
    const release = await acquire(path.join(dir, "admission"));
    try {
      await action();
    } finally {
      await release();
    }
  };
  const readers = path.join(dir, "readers");

  if (mode === "exclusive") {
    const release = await acquire(dir);
    try {
      await withAdmission(async () => {
        hostFs.mkdirSync(readers, { recursive: true });
        for (const entry of hostFs.readdirSync(readers, { withFileTypes: true })) {
          if (!entry.isDirectory()) {
            throw new Error(`invalid operation lease entry: ${entry.name}`);
          }
          const reader = path.join(readers, entry.name);
          // Only an atomic acquisition proves that an abandoned reader is free.
          // ELOCKED and unexpected IO errors must both refuse the writer.
          const releaseReader = await acquire(reader, 0);
          await releaseReader();
          hostFs.rmSync(reader, { recursive: true });
        }
      });
      return release;
    } catch (error) {
      await release();
      throw error;
    }
  }

  // This separate lease retains whole-command serialization within one
  // worktree without excluding ordinary work in another worktree.
  let releaseWorktree: (() => Promise<void>) | undefined;
  if (worktree) {
    releaseWorktree = await acquire(path.join(dir, "worktrees", encodeURIComponent(worktree)), LOCK_RETRIES, "worktree");
  }
  const reader = path.join(readers, randomUUID());
  let releaseReader: (() => Promise<void>) | undefined;
  try {
    await withAdmission(async () => {
      // Never wait for the writer while holding admission. A writer takes its
      // lease first, then admission, so this probe must be non-blocking.
      const releaseWriterProbe = await acquire(dir, 0);
      await releaseWriterProbe();
      releaseReader = await acquire(reader, 0);
    });
  } catch (error) {
    try {
      await releaseReader?.();
    } finally {
      await releaseWorktree?.();
    }
    throw error;
  }
  return async () => {
    try {
      await withAdmission(async () => {
        await releaseReader!();
        hostFs.rmSync(reader, { recursive: true });
      });
    } finally {
      await releaseWorktree?.();
    }
  };
}
