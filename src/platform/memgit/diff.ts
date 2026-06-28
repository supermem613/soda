// Handrolled in-process unified diff: a from-scratch stand-in for
// `git diff --no-index --no-color -- <a> <b>`, for the zero-IO PAL.
//
// soda consumes only the hunk portion of git's diff: clDiff strips everything
// before the first `@@` (chunkOnly) and renderPatch regenerates the file header.
// So the fidelity bar -- enforced byte-for-byte by test/unit/diff-parity.test.ts
// against real git -- is the hunk stream from `@@` onward: the `@@ -a,b +c,d @@
// heading` lines (with git's default funcname heading), the space/-/+ body, and
// the `\ No newline at end of file` marker. The file header we emit is a valid
// shell (diff --git / --- / +++) that renderPatch rewrites; its exact bytes are
// not asserted because soda never shows them.

import fs from "node:fs";

interface BackendResult {
  status: number;
  stdout: Buffer;
  stderr: string;
}

type Op = { t: "="; s: string } | { t: "-"; s: string } | { t: "+"; s: string };

/** Split into git lines, each token KEEPING its trailing "\n"; a final unterminated line lacks it. */
function splitLines(buf: Buffer): string[] {
  const s = buf.toString("utf8");
  if (s.length === 0) {
    return [];
  }
  const lines: string[] = [];
  let start = 0;
  for (let i = 0; i < s.length; i += 1) {
    if (s[i] === "\n") {
      lines.push(s.slice(start, i + 1));
      start = i + 1;
    }
  }
  if (start < s.length) {
    lines.push(s.slice(start));
  }
  return lines;
}

/** Myers O(ND) shortest edit script over line arrays. */
function myers(a: string[], b: string[]): Op[] {
  const n = a.length;
  const m = b.length;
  const max = n + m;
  const offset = max;
  const trace: Int32Array[] = [];
  let v = new Int32Array(2 * max + 1);
  for (let d = 0; d <= max; d += 1) {
    trace.push(v.slice());
    for (let k = -d; k <= d; k += 2) {
      let x: number;
      if (k === -d || (k !== d && v[offset + k - 1] < v[offset + k + 1])) {
        x = v[offset + k + 1];
      } else {
        x = v[offset + k - 1] + 1;
      }
      let y = x - k;
      while (x < n && y < m && a[x] === b[y]) {
        x += 1;
        y += 1;
      }
      v[offset + k] = x;
      if (x >= n && y >= m) {
        return backtrack(trace, a, b, offset);
      }
    }
    v = v.slice();
  }
  return [];
}

function backtrack(trace: Int32Array[], a: string[], b: string[], offset: number): Op[] {
  const ops: Op[] = [];
  let x = a.length;
  let y = b.length;
  for (let d = trace.length - 1; d >= 0; d -= 1) {
    const v = trace[d];
    const k = x - y;
    let prevK: number;
    if (k === -d || (k !== d && v[offset + k - 1] < v[offset + k + 1])) {
      prevK = k + 1;
    } else {
      prevK = k - 1;
    }
    const prevX = v[offset + prevK];
    const prevY = prevX - prevK;
    while (x > prevX && y > prevY) {
      ops.push({ t: "=", s: a[x - 1] });
      x -= 1;
      y -= 1;
    }
    if (d > 0) {
      if (x === prevX) {
        ops.push({ t: "+", s: b[y - 1] });
        y -= 1;
      } else {
        ops.push({ t: "-", s: a[x - 1] });
        x -= 1;
      }
    }
  }
  ops.reverse();
  return ops;
}

const FUNC = /^[A-Za-z$_]/;

/** git treats a blob as binary if it has a NUL byte in the first 8000 bytes. */
function isBinary(buf: Buffer): boolean {
  const n = Math.min(buf.length, 8000);
  for (let i = 0; i < n; i += 1) {
    if (buf[i] === 0) {
      return true;
    }
  }
  return false;
}

/**
 * Format the unified hunk stream for the two line lists, matching git's
 * `diff --no-index` body: 3 context lines, hunks merged when within 6 lines,
 * `@@ -a,b +c,d @@ heading` with git's default funcname heading, and the
 * no-newline marker.
 */
function formatHunks(aLines: string[], bLines: string[]): string {
  const ops = myers(aLines, bLines);
  const ctx = 3;
  // Group op indices into hunks: a change plus surrounding context, merged when
  // separated by <= 2*ctx unchanged lines.
  const changeIdx: number[] = [];
  ops.forEach((op, i) => {
    if (op.t !== "=") {
      changeIdx.push(i);
    }
    void op;
  });
  if (changeIdx.length === 0) {
    return "";
  }
  const groups: Array<[number, number]> = [];
  let gStart = changeIdx[0];
  let gEnd = changeIdx[0];
  for (let i = 1; i < changeIdx.length; i += 1) {
    // git merges two change regions into one hunk when the unchanged gap
    // between them is <= 2*ctx (their context windows touch or overlap).
    if (changeIdx[i] - gEnd - 1 <= 2 * ctx) {
      gEnd = changeIdx[i];
    } else {
      groups.push([gStart, gEnd]);
      gStart = changeIdx[i];
      gEnd = changeIdx[i];
    }
  }
  groups.push([gStart, gEnd]);

  let out = "";
  for (const [cs, ce] of groups) {
    const lo = Math.max(0, cs - ctx);
    const hi = Math.min(ops.length - 1, ce + ctx);
    // Compute hunk line numbers (1-based) and counts.
    let aStart = 0;
    let bStart = 0;
    for (let i = 0; i < lo; i += 1) {
      if (ops[i].t !== "+") {
        aStart += 1;
      }
      if (ops[i].t !== "-") {
        bStart += 1;
      }
    }
    let aCount = 0;
    let bCount = 0;
    for (let i = lo; i <= hi; i += 1) {
      if (ops[i].t !== "+") {
        aCount += 1;
      }
      if (ops[i].t !== "-") {
        bCount += 1;
      }
    }
    const aHdr = aCount === 1 ? `${aStart + 1}` : `${aCount === 0 ? aStart : aStart + 1},${aCount}`;
    const bHdr = bCount === 1 ? `${bStart + 1}` : `${bCount === 0 ? bStart : bStart + 1},${bCount}`;
    // Funcname heading: nearest preceding source line starting with a func char.
    let heading = "";
    for (let j = aStart - 1; j >= 0; j -= 1) {
      const content = aLines[j].endsWith("\n") ? aLines[j].slice(0, -1) : aLines[j];
      if (FUNC.test(content)) {
        heading = content;
        break;
      }
    }
    out += `@@ -${aHdr} +${bHdr} @@${heading ? ` ${heading}` : ""}\n`;
    for (let i = lo; i <= hi; i += 1) {
      const op = ops[i];
      const prefix = op.t === "=" ? " " : op.t;
      if (op.s.endsWith("\n")) {
        out += `${prefix}${op.s}`;
      } else {
        // A token without a trailing newline is an unterminated final line.
        out += `${prefix}${op.s}\n\\ No newline at end of file\n`;
      }
    }
  }
  return out;
}

/** Run `git diff --no-index` in-process; exit 1 when differences exist, else 0. */
export function diffNoIndex(args: string[]): BackendResult {
  const paths = args.slice(1).filter((a) => !a.startsWith("-"));
  const [left, right] = paths;
  const leftBuf = fs.readFileSync(left);
  const rightBuf = fs.readFileSync(right);
  if (isBinary(leftBuf) || isBinary(rightBuf)) {
    if (leftBuf.equals(rightBuf)) {
      return { status: 0, stdout: Buffer.alloc(0), stderr: "" };
    }
    const header = `diff --git a/${left} b/${right}\n`;
    return {
      status: 1,
      stdout: Buffer.from(`${header}Binary files a/${left} and b/${right} differ\n`, "utf8"),
      stderr: "",
    };
  }
  const body = formatHunks(splitLines(leftBuf), splitLines(rightBuf));
  if (body === "") {
    return { status: 0, stdout: Buffer.alloc(0), stderr: "" };
  }
  const header = `diff --git a/${left} b/${right}\n--- a/${left}\n+++ b/${right}\n`;
  return { status: 1, stdout: Buffer.from(header + body, "utf8"), stderr: "" };
}

/** The hunk stream only (from the first `@@`), for callers that strip the header. */
export function diffHunks(leftBuf: Buffer, rightBuf: Buffer): string {
  // Binary blobs have no line hunks (git emits "Binary files ... differ"); soda
  // strips everything before the first @@, so a binary edit contributes nothing.
  if (isBinary(leftBuf) || isBinary(rightBuf)) {
    return "";
  }
  return formatHunks(splitLines(leftBuf), splitLines(rightBuf));
}
