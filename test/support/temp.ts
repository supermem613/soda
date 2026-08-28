import fs from "node:fs";
import path from "node:path";

const RETRYABLE_REMOVE_CODES = new Set(["EBUSY", "ENOTEMPTY", "EPERM"]);

function sleepSync(ms: number): void {
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
}

function clearReadOnlyRecursive(target: string): void {
  let stat: fs.Stats;
  try {
    stat = fs.lstatSync(target);
  } catch {
    return;
  }
  try {
    fs.chmodSync(target, 0o700);
  } catch {
    // Removal below reports any path that remains blocked.
  }
  if (!stat.isDirectory()) {
    return;
  }
  let children: string[];
  try {
    children = fs.readdirSync(target);
  } catch {
    return;
  }
  for (const child of children) {
    clearReadOnlyRecursive(path.join(target, child));
  }
}

export function removeTempDir(dir: string): void {
  const deadline = Date.now() + (process.platform === "win32" ? 10_000 : 0);
  for (;;) {
    try {
      fs.rmSync(dir, { recursive: true, force: true });
      return;
    } catch (err) {
      const code = (/* SAFETY: asserted as NodeJS.ErrnoException. */ err as NodeJS.ErrnoException).code;
      if (!fs.existsSync(dir) || !RETRYABLE_REMOVE_CODES.has(code ?? "") || Date.now() >= deadline) {
        throw err;
      }
      // Only git object files are normally read-only, so the success path must
      // not pay for a whole extra lstat-and-chmod walk of the tree. Clearing
      // the flags is deferred to this retry, which preserves the previous
      // behaviour for every tree that genuinely needs it.
      clearReadOnlyRecursive(dir);
      sleepSync(100);
    }
  }
}
