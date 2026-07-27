import { fs } from "../platform/hostFs.js";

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

/**
 * Trim a hunk heading the way git does: cap it at 80 BYTES of UTF-8, never
 * splitting a character, then strip trailing blanks.
 *
 * All three details are load bearing and were measured against git. The budget
 * is bytes, so a multi-byte character spends more of it than a character count
 * suggests. The cap is applied before the trim, because trimming first leaves a
 * trailing blank behind whenever the byte at the cap is one, which real
 * signatures hit often. And a character is never cut in half, so a heading that
 * would straddle the cap stops at the last whole character before it.
 */
function capHeading(text: string): string {
  if (Buffer.byteLength(text, "utf8") <= HEADING_BYTES) {
    return text.replace(/\s+$/, "");
  }
  let end = 0;
  let bytes = 0;
  for (const character of text) {
    const width = Buffer.byteLength(character, "utf8");
    if (bytes + width > HEADING_BYTES) {
      break;
    }
    bytes += width;
    end += character.length;
  }
  return text.slice(0, end).replace(/\s+$/, "");
}

const HEADING_BYTES = 80;

/**
 * Normalize a Myers edit script the way git presents one.
 *
 * git compacts each side separately. Where a deleted or inserted line could
 * equally well be its neighbour, git slides the change so it joins an adjacent
 * change on the same side, which is why a deletion can move up to meet another
 * deletion while an insertion in the same neighbourhood stays where it is.
 * Myers leaves the context line stranded in the middle instead. Sliding is only
 * applied when it closes a one-line gap between two changed runs, because an
 * isolated run keeps the position Myers already gave it.
 *
 * Working on per-side changed flags rather than on the op list is what makes
 * this safe: the lines never move, only the flags, so the file each side
 * describes cannot drift.
 */
function compactOps(ops: Op[]): Op[] {
  const aLines: string[] = [];
  const bLines: string[] = [];
  const aChanged: boolean[] = [];
  const bChanged: boolean[] = [];
  for (const op of ops) {
    if (op.t !== "+") {
      aLines.push(op.s);
      aChanged.push(op.t === "-");
    }
    if (op.t !== "-") {
      bLines.push(op.s);
      bChanged.push(op.t === "+");
    }
  }

  slideAllRuns(aLines, aChanged, bLines, bChanged);

  const out: Op[] = [];
  let i = 0;
  let j = 0;
  while (i < aLines.length || j < bLines.length) {
    if (i < aLines.length && aChanged[i]) {
      out.push({ t: "-", s: aLines[i] });
      i += 1;
      continue;
    }
    if (j < bLines.length && bChanged[j]) {
      out.push({ t: "+", s: bLines[j] });
      j += 1;
      continue;
    }
    out.push({ t: "=", s: aLines[i] });
    i += 1;
    j += 1;
  }
  return out;
}

/**
 * Pair the unchanged lines of the two sides. Unchanged lines match up in order,
 * so this gives, for each unchanged line, the index of the line it appears
 * beside in the rendered diff.
 */
function pairUnchanged(aChanged: boolean[], bChanged: boolean[]): { aToB: number[]; bToA: number[] } {
  const aToB = new Array<number>(aChanged.length).fill(-1);
  const bToA = new Array<number>(bChanged.length).fill(-1);
  let i = 0;
  let j = 0;
  while (i < aChanged.length && j < bChanged.length) {
    if (aChanged[i]) {
      i += 1;
    } else if (bChanged[j]) {
      j += 1;
    } else {
      aToB[i] = j;
      bToA[j] = i;
      i += 1;
      j += 1;
    }
  }
  return { aToB, bToA };
}

/**
 * Slide one changed run up by one, on either side, when doing so joins it to an
 * adjacent change. The neighbouring change may be on the same side or on the
 * other one: a lone insertion still slides up to sit beside the deletion it
 * replaces, which is what makes a replaced line render as one group.
 */
function slideOnce(
  lines: string[],
  changed: boolean[],
  otherChanged: boolean[],
  toOther: number[],
): boolean {
  for (let start = 0; start < changed.length; start += 1) {
    if (!changed[start] || (start > 0 && changed[start - 1]) || start === 0) {
      continue;
    }
    let end = start;
    while (end < changed.length && changed[end]) {
      end += 1;
    }
    if (lines[start - 1] !== lines[end - 1]) {
      continue;
    }
    const sameSide = start >= 2 && changed[start - 2];
    const partner = toOther[start - 1];
    const otherSide = partner > 0 && otherChanged[partner - 1];
    if (!sameSide && !otherSide) {
      continue;
    }
    changed[start - 1] = true;
    changed[end - 1] = false;
    return true;
  }
  return false;
}

/** Slide runs on both sides until nothing else joins up. */
function slideAllRuns(aLines: string[], aChanged: boolean[], bLines: string[], bChanged: boolean[]): void {
  for (;;) {
    const { aToB, bToA } = pairUnchanged(aChanged, bChanged);
    if (slideOnce(aLines, aChanged, bChanged, aToB)) {
      continue;
    }
    if (slideOnce(bLines, bChanged, aChanged, bToA)) {
      continue;
    }
    return;
  }
}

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
  const ops = compactOps(myers(aLines, bLines));
  const ctx = 3;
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
    let heading = "";
    for (let j = aStart - 1; j >= 0; j -= 1) {
      const content = aLines[j].endsWith("\n") ? aLines[j].slice(0, -1) : aLines[j];
      if (FUNC.test(content)) {
        heading = capHeading(content);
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
        out += `${prefix}${op.s}\n\\ No newline at end of file\n`;
      }
    }
  }
  return out;
}

/** Render one already-read file pair exactly as `diff --no-index` would. */
function diffFilePair(left: string, right: string, leftBuf: Buffer, rightBuf: Buffer): string {
  if (isBinary(leftBuf) || isBinary(rightBuf)) {
    if (leftBuf.equals(rightBuf)) {
      return "";
    }
    return `diff --git a/${left} b/${right}\nBinary files a/${left} and b/${right} differ\n`;
  }
  const body = formatHunks(splitLines(leftBuf), splitLines(rightBuf));
  if (body === "") {
    return "";
  }
  return `diff --git a/${left} b/${right}\n--- a/${left}\n+++ b/${right}\n${body}`;
}

function isDirectory(p: string): boolean {
  try {
    return fs.statSync(p).isDirectory();
  } catch {
    return false;
  }
}

/** Entry names directly under a directory, ignoring nested directories. */
function fileNamesIn(dir: string): string[] {
  try {
    return fs.readdirSync(dir).filter((name) => !isDirectory(`${dir}/${name}`));
  } catch {
    return [];
  }
}

/** Run `git diff --no-index` in-process; exit 1 when differences exist, else 0. */
export function diffNoIndex(args: string[]): BackendResult {
  const paths = args.slice(1).filter((a) => !a.startsWith("-"));
  const [left, right] = paths;
  const done = (text: string): BackendResult =>
    text === ""
      ? { status: 0, stdout: Buffer.alloc(0), stderr: "" }
      : { status: 1, stdout: Buffer.from(text, "utf8"), stderr: "" };

  // Directory form: git pairs entries by their path relative to each root and
  // emits one section per differing pair, in sorted order. A name present on
  // only one side diffs against empty content. Callers that batch many file
  // pairs into two directories depend on this.
  if (isDirectory(left) || isDirectory(right)) {
    const names = [...new Set([...fileNamesIn(left), ...fileNamesIn(right)])].sort();
    let out = "";
    for (const name of names) {
      const leftPath = `${left}/${name}`;
      const rightPath = `${right}/${name}`;
      const leftBuf = fs.existsSync(leftPath) ? fs.readFileSync(leftPath) : Buffer.alloc(0);
      const rightBuf = fs.existsSync(rightPath) ? fs.readFileSync(rightPath) : Buffer.alloc(0);
      out += diffFilePair(leftPath, rightPath, leftBuf, rightBuf);
    }
    return done(out);
  }

  return done(diffFilePair(left, right, fs.readFileSync(left), fs.readFileSync(right)));
}

/** The hunk stream only (from the first `@@`), for callers that strip the header. */
export function diffHunks(leftBuf: Buffer, rightBuf: Buffer): string {
  if (isBinary(leftBuf) || isBinary(rightBuf)) {
    return "";
  }
  return formatHunks(splitLines(leftBuf), splitLines(rightBuf));
}
