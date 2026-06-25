import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { gitBuf } from "../git/plumbing.js";

/** The characters a git conflict marker is built from: the ours/base/theirs
 *  fences (`<`, `|`, `>`) and the separator (`=`). */
const MARKER_CHARS = new Set(["<", "|", "=", ">"]);

/**
 * The longest run of a single conflict-marker character at the start of any line
 * in `buf`. A content line like `=======` (or `<<<<<<<` pasted from another
 * conflict) returns its run length, which is what a too-short marker would
 * collide with.
 */
function longestMarkerRun(buf: Buffer): number {
  let max = 0;
  for (const line of buf.toString("utf8").split("\n")) {
    const ch = line[0];
    if (ch === undefined || !MARKER_CHARS.has(ch)) {
      continue;
    }
    let run = 1;
    while (run < line.length && line[run] === ch) {
      run += 1;
    }
    if (run > max) {
      max = run;
    }
  }
  return max;
}

/**
 * 3-way merge of `ours` and `theirs` over `base`, via `git merge-file`. This is
 * the shared blob spine the whole merge engine is built on: every conflict
 * shape ultimately reduces to a three-side blob merge here.
 *
 * The result bytes carry standard `<<<<<<<` / `=======` / `>>>>>>>` markers when
 * the merge is not clean, so the caller can either persist them as the
 * materialized conflict view or, when clean, write the merged content directly.
 *
 * Marker length grows past any marker-like run already present in the three
 * sides, so content that itself contains a `=======` (or a conflict pasted from
 * elsewhere) can never be confused with the real fences. This mirrors jj and
 * git's own `--marker-size` collision handling and keeps a materialized conflict
 * unambiguously parseable.
 */
export function threeWayMergeBlob(
  repoRoot: string,
  ours: Buffer,
  base: Buffer,
  theirs: Buffer,
  opts: { diff3?: boolean } = {},
): { clean: boolean; bytes: Buffer; markerSize: number } {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-carry-"));
  try {
    const ourPath = path.join(dir, "ours");
    const basePath = path.join(dir, "base");
    const theirPath = path.join(dir, "theirs");
    fs.writeFileSync(ourPath, ours);
    fs.writeFileSync(basePath, base);
    fs.writeFileSync(theirPath, theirs);
    // Grow the fences one past the longest marker-like run in any side so they
    // cannot collide with content; 7 is git's default and the common case.
    const longest = Math.max(longestMarkerRun(ours), longestMarkerRun(base), longestMarkerRun(theirs));
    const markerSize = Math.max(7, longest + 1);
    const args = ["merge-file", "-p"];
    if (opts.diff3) {
      // --diff3 additionally emits the `|||||||` base block between the ours and
      // theirs sides. The conflict-region boundaries are IDENTICAL to the 2-way
      // output (same xdl_merge algorithm), so the structured chunk parse derived
      // from this output matches the 2-way worktree markers exactly.
      args.push("--diff3");
    }
    if (markerSize > 7) {
      args.push(`--marker-size=${markerSize}`);
    }
    args.push(ourPath, basePath, theirPath);
    // git merge-file exit code: 0 clean, >0 number of conflicts, <0 error.
    const r = gitBuf(args, { cwd: repoRoot });
    return { clean: r.status === 0, bytes: r.stdout, markerSize };
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}
