import fs from "node:fs";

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
