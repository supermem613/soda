import { fs } from "../platform/hostFs.js";

/**
 * Apply a git file mode ("100644" / "100755") to a worktree file. Only the
 * executable bit is meaningful, and only on POSIX: on Windows git tracks no exec
 * bit, so this is a no-op there. The read/write bits are preserved; only the
 * exec bit is set or cleared so accepting a side restores that side's exec state
 * exactly, in both directions. Unknown modes are ignored.
 */
export function applyFileMode(abs: string, mode: string | null | undefined): void {
  if (process.platform === "win32") {
    return;
  }
  if (mode !== "100644" && mode !== "100755") {
    return;
  }
  try {
    const base = fs.statSync(abs).mode & 0o777;
    const next = mode === "100755" ? base | 0o111 : base & ~0o111;
    fs.chmodSync(abs, next);
  } catch {
    // best effort: a missing file or an unsupported fs simply keeps its mode.
  }
}

/**
 * The git file mode of a worktree file as soda tracks it: "100755" when the
 * executable bit is set on POSIX, "100644" otherwise. Mirrors git's own
 * exec-bit-only tracking, so on Windows (no exec bit) it is always "100644".
 */
export function currentFileMode(abs: string): string {
  try {
    if (process.platform !== "win32" && (fs.statSync(abs).mode & 0o111) !== 0) {
      return "100755";
    }
  } catch {
    // fall through to the default
  }
  return "100644";
}
