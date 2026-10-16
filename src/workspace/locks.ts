import { fs, getHostFs } from "../platform/hostFs.js";
import { acquireIndependentLock } from "../platform/proc.js";
import { acquireOperationLock, LOCK_RETRIES, type OperationLockMode } from "../platform/operationLock.js";
import path from "node:path";
import { isRuntimeString } from "../domain/runtime-type.js";

import { ensureDir } from "./paths.js";
import { SodaError } from "../errors.js";

const LOCK_STALE_MS = 30_000;

/**
 * Widened staleness window for the submit-atomic lock. A submit that hashes and
 * commits a large changelist holds this lock while git streams gigabytes, which
 * can take far longer than the default 30s window even when the work is async.
 * If the window lapses a concurrent submit may steal the lock and both violate
 * the atomic-commit invariant. The primary guard is keeping submit's heavy git
 * work off the event loop so proper-lockfile can refresh the lock, and this
 * wider window is defense in depth for a brief synchronous burst. Every reader
 * of submit-atomic held-state must measure staleness against THIS window, not
 * the default, or a long live submit reads as crashed. The cost is that a truly
 * crashed submit's lock takes up to this long to be recognised as stale, which
 * self-heal and recovery-scan tolerate because they detect any work that landed.
 */
export const SUBMIT_LOCK_STALE_MS = 120_000;

export { LOCK_STALE_MS };

/**
 * Release codes proper-lockfile raises when the lock it is asked to release was
 * already compromised, stolen, or removed. Releasing in that state is expected
 * after a compromise and must not mask the real command outcome, so safeRelease
 * swallows exactly these. Any other failure (for example EPERM or EIO) can leave
 * a real stale lock directory behind and must surface rather than be hidden.
 */
const EXPECTED_RELEASE_CODES = new Set(["ERELEASED", "ECOMPROMISED", "ENOENT"]);

/**
 * Wrap a proper-lockfile acquisition failure (typically ELOCKED) in a structured
 * SodaError so a contended lock produces the normal JSON envelope instead of the
 * "internal error" fallback. The underlying code is preserved for the journal.
 */
export function lockAcquireError(dir: string, cause: NodeJS.ErrnoException): SodaError {
  return new SodaError({
    sdMessage: cause.name === "OperationBusyError"
      ? cause.message
      : `soda: ${path.basename(dir)} is locked by another sd operation.`,
    hint: "Another sd command holds this lock. Wait for it to finish, then retry.",
    exitCode: 2,
    code: isRuntimeString(cause.code) ? cause.code : undefined,
    cause,
  });
}

/**
 * Structured failure for a lock that proper-lockfile reported as compromised
 * while the guarded work was running. Carries code ECOMPROMISED so recoveryScan
 * still finds the journal end-record it keys on. The result of a compromised
 * operation is untrusted by design: soda fails loudly rather than reporting a
 * success whose mutual-exclusion invariant was violated. Submit is safe to
 * re-run because its self-heal detects any commit that already landed.
 */
export function lockCompromisedError(dir: string, cause: Error): SodaError {
  return new SodaError({
    sdMessage: `soda: the lock on ${path.basename(dir)} was lost before the operation finished; its result is not trusted.`,
    hint: "A concurrent sd operation or a stalled process invalidated the lock. Re-run the command; sd detects any work that already landed.",
    exitCode: 2,
    code: "ECOMPROMISED",
    cause,
  });
}

/**
 * Release a lock without letting an already-compromised release crash cleanup or
 * hide a genuine stale-lock failure. Swallows only EXPECTED_RELEASE_CODES.
 */
export async function safeRelease(release: () => Promise<void>, _dir: string): Promise<void> {
  try {
    await release();
  } catch (err) {
    const code = (/* SAFETY: asserted as NodeJS.ErrnoException. */ err as NodeJS.ErrnoException).code;
    if (isRuntimeString(code) && EXPECTED_RELEASE_CODES.has(code)) {
      return;
    }
    throw err;
  }
}

/**
 * Run the guarded function, then always release the lock, then decide the
 * outcome. A failure inside `fn` propagates unchanged because it is the most
 * specific signal. Otherwise, if the lock was compromised during the run, the
 * completed result is not trusted and a structured ECOMPROMISED error is raised.
 * Release happens before the compromise check so proper-lockfile's update timer
 * is stopped and cannot record a spurious compromise after the work finished.
 */
export async function runGuarded<T>(
  dir: string,
  release: () => Promise<void>,
  getCompromise: () => Error | null,
  fn: () => Promise<T>,
): Promise<T> {
  let value: T;
  let fnError: unknown;
  let threw = false;
  try {
    value = await fn();
  } catch (err) {
    threw = true;
    fnError = err;
  }
  await safeRelease(release, dir);
  if (threw) {
    throw fnError;
  }
  const compromise = getCompromise();
  if (compromise) {
    throw lockCompromisedError(dir, compromise);
  }
  return value!;
}

/**
 * Wrap an async function with proper-lockfile against a directory.
 * Used to serialize all workspace mutations under ~/.sd/.
 * Lock is held against a dedicated `.lock` file inside `dir` so a missing
 * directory doesn't trip up the lock acquisition.
 *
 * `opts.stale` overrides the staleness window and exists so tests can drive a
 * real compromise deterministically. `opts.onCompromised` is a test observer
 * fired after soda records the compromise; production callers omit both.
 */
export async function withLock<T>(
  dir: string,
  fn: () => Promise<T>,
  opts: { stale?: number; onCompromised?: (err: Error) => void } = {},
): Promise<T> {
  const { default: lockfile } = await import("proper-lockfile");
  ensureDir(dir);
  const lockTarget = path.join(dir, ".lock");
  if (!fs.existsSync(lockTarget)) {
    fs.writeFileSync(lockTarget, "");
  }
  let compromise: Error | null = null;
  const lockOptions = /* SAFETY: asserted as Parameters<typeof lockfile.lock>[1]. */ {
    retries: LOCK_RETRIES,
    stale: opts.stale ?? LOCK_STALE_MS,
    // proper-lockfile's default onCompromised rethrows from an internal update
    // timer. That throw escapes every command's try/catch and, with no
    // process-level uncaughtException handler, crashes the whole process during
    // a long-held lock (for example a multi-minute submit whose synchronous git
    // work stalls the update timer past the stale window). Capture the
    // compromise instead so runGuarded can release the lock and surface a
    // structured, retryable SodaError through the normal error funnel.
    onCompromised: (err: Error) => {
      compromise = err;
      opts.onCompromised?.(err);
    },
    // Route lock IO through the active hostFs backend so lock files under a
    // memory-backed sandbox stay in memory. getHostFs() returns the concrete
    // backend (real node:fs in production, the in-memory overlay in e2e) rather
    // than the seam proxy, whose empty target breaks proper-lockfile's
    // non-configurable mtime-precision cache symbol.
    fs: getHostFs(),
  } as Parameters<typeof lockfile.lock>[1];
  let release: () => Promise<void>;
  try {
    release = await lockfile.lock(lockTarget, lockOptions);
  } catch (err) {
    throw lockAcquireError(dir, /* SAFETY: asserted as NodeJS.ErrnoException. */ err as NodeJS.ErrnoException);
  }
  return runGuarded(dir, release, () => compromise, fn);
}

/**
 * Hold a real-filesystem lock whose heartbeat stays live while the main thread
 * performs synchronous work. The worker owns the only proper-lockfile lease.
 */
export async function withIndependentHeartbeatLock<T>(
  dir: string,
  fn: () => Promise<T>,
  operationMode?: OperationLockMode,
  worktree?: string,
): Promise<T> {
  ensureDir(dir);
  const lockTarget = path.join(dir, ".lock");
  if (!fs.existsSync(lockTarget)) {
    fs.writeFileSync(lockTarget, "");
  }
  let lease;
  try {
    lease = await acquireIndependentLock(lockTarget, LOCK_STALE_MS, operationMode, worktree);
  } catch (err) {
    throw lockAcquireError(dir, /* SAFETY: asserted as NodeJS.ErrnoException. */ err as NodeJS.ErrnoException);
  }

  let compromise: Error | null = null;
  return runGuarded(
    dir,
    async () => {
      const outcome = await lease.release();
      compromise = outcome.compromise;
      if (outcome.releaseError) {
        throw outcome.releaseError;
      }
    },
    () => compromise,
    fn,
  );
}

export async function withMemoryOperationLock<T>(
  dir: string,
  mode: OperationLockMode,
  fn: () => Promise<T>,
  worktree?: string,
): Promise<T> {
  let compromise: Error | null = null;
  let release: () => Promise<void>;
  try {
    release = await acquireOperationLock(dir, mode, getHostFs(), LOCK_STALE_MS, (error) => {
      compromise = error;
    }, worktree);
  } catch (error) {
    throw lockAcquireError(dir, /* SAFETY: lock failures carry optional Node error codes. */ error as NodeJS.ErrnoException);
  }
  return runGuarded(dir, release, () => compromise, fn);
}

/**
 * Non-blocking probe of whether a `withLock(dir)` lock is currently held by a
 * live process. `staleMs` sets the staleness window and defaults to the same
 * window as a default `withLock`. A caller probing a lock held with a wider
 * window, such as submit-atomic, must pass that lock's window so a long live
 * holder is not misread as crashed. A lock orphaned by a crashed process reads
 * as free once it goes stale. Returns false when nothing has ever locked `dir`.
 * Never throws; an unreadable lock is treated as not held so a probe can never
 * block a command.
 */
export async function isLockHeld(dir: string, staleMs: number = LOCK_STALE_MS): Promise<boolean> {
  const lockTarget = path.join(dir, ".lock");
  if (!fs.existsSync(lockTarget)) {
    return false;
  }
  try {
    const { default: lockfile } = await import("proper-lockfile");
    const checkOptions = /* SAFETY: asserted as Parameters<typeof lockfile.check>[1]. */ { stale: staleMs, fs: getHostFs() } as Parameters<typeof lockfile.check>[1];
    return await lockfile.check(lockTarget, checkOptions);
  } catch {
    return false;
  }
}
