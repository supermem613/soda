import { splitLines } from "./lines.js";
import type { Region } from "./materialize.js";

/**
 * A neutral (unowned) diff segment in worktree order. `common` lines are
 * present unchanged in both HEAD and the worktree. `change` is a contiguous
 * region that rewrites `headLines` (its HEAD pre-image) to `newLines` (its
 * worktree post-image); a pure insertion has empty `headLines`, a pure
 * deletion has empty `newLines`.
 *
 * Alignment is deliberately ownership-free: it computes WHAT changed, and a
 * later assignment step decides WHICH changelist owns each `change` segment.
 * soda owns this line correspondence so chunk boundaries never depend on git's
 * diff-hunk grouping; git is only ever used as a byte-equality oracle in tests.
 */
export type DiffSegment =
  | { kind: "common"; headStart: number; workStart: number; lines: Buffer[] }
  | { kind: "change"; headStart: number; workStart: number; headLines: Buffer[]; newLines: Buffer[] };

// latin1 is a lossless byte<->string mapping, so two line buffers compare
// equal here iff they are byte-for-byte identical (terminators included).
function key(b: Buffer): string {
  return b.toString("latin1");
}

/**
 * Line-level alignment of HEAD against the worktree via a longest-common-
 * subsequence backtrace. Returns the change/common segmentation in worktree
 * order. Adjacent deletes and inserts coalesce into one `change` segment so a
 * replaced region is a single unit.
 *
 * The dynamic-programming table is O(headLines x worktreeLines); a linear-space
 * Myers variant is a later optimization if large-file performance demands it.
 * Correctness first: the round-trip invariant (base == HEAD, union == worktree)
 * is what every downstream reconstruction depends on.
 */
export function alignLines(head: Buffer, work: Buffer): DiffSegment[] {
  const a = splitLines(head);
  const b = splitLines(work);
  const ak = a.map(key);
  const bk = b.map(key);
  const n = a.length;
  const m = b.length;

  // dp[i][j] = LCS length of a[i..n) and b[j..m).
  const dp: number[][] = Array.from({ length: n + 1 }, () => new Array<number>(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      dp[i][j] = ak[i] === bk[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }

  const segs: DiffSegment[] = [];
  let pendHead: Buffer[] = [];
  let pendNew: Buffer[] = [];
  let commonRun: Buffer[] = [];

  const flushChange = (): void => {
    if (pendHead.length || pendNew.length) {
      segs.push({ kind: "change", headStart: 0, workStart: 0, headLines: pendHead, newLines: pendNew });
      pendHead = [];
      pendNew = [];
    }
  };
  const flushCommon = (): void => {
    if (commonRun.length) {
      segs.push({ kind: "common", headStart: 0, workStart: 0, lines: commonRun });
      commonRun = [];
    }
  };

  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (ak[i] === bk[j]) {
      flushChange();
      commonRun.push(a[i]);
      i++;
      j++;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) {
      // Deterministic tie-break: prefer advancing HEAD (a delete) so the same
      // input always yields the same segmentation.
      flushCommon();
      pendHead.push(a[i]);
      i++;
    } else {
      flushCommon();
      pendNew.push(b[j]);
      j++;
    }
  }
  flushCommon();
  while (i < n) {
    pendHead.push(a[i]);
    i++;
  }
  while (j < m) {
    pendNew.push(b[j]);
    j++;
  }
  flushChange();

  // Position pass: stamp each segment's HEAD and worktree line offsets so
  // chunk ownership can anchor a change to its HEAD pre-image range.
  let h = 0;
  let w = 0;
  for (const s of segs) {
    s.headStart = h;
    s.workStart = w;
    if (s.kind === "common") {
      h += s.lines.length;
      w += s.lines.length;
    } else {
      h += s.headLines.length;
      w += s.newLines.length;
    }
  }

  return segs;
}

/**
 * Assign every change segment to a single changelist, yielding regions the
 * reconstruction primitives consume. This is the whole-file ownership case
 * (auto-discovery sinking a file's changes into one CL); finer per-segment
 * assignment is layered on top later.
 */
export function assignAll(segments: readonly DiffSegment[], cl: string): Region[] {
  return segments.map((s) =>
    s.kind === "common"
      ? { kind: "keep", lines: s.lines }
      : { kind: "edit", cl, headLines: s.headLines, newLines: s.newLines },
  );
}
