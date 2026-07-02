import { fs } from "../platform/hostFs.js";

interface BackendResult {
  status: number;
  stdout: Buffer;
  stderr: string;
}

/**
 * Split a buffer into git "lines": every line keeps its trailing "\n"; a final
 * line without a newline is kept verbatim so join() round-trips the bytes.
 */
function splitLines(buf: Buffer): string[] {
  const s = buf.toString("utf8");
  if (s.length === 0) {
    return [];
  }
  const out: string[] = [];
  let start = 0;
  for (let i = 0; i < s.length; i += 1) {
    if (s[i] === "\n") {
      out.push(s.slice(start, i + 1));
      start = i + 1;
    }
  }
  if (start < s.length) {
    out.push(s.slice(start));
  }
  return out;
}

/** Map each base line index to its matched index in `other` (LCS), or -1. */
function matchMap(base: string[], other: string[]): number[] {
  const n = base.length;
  const m = other.length;
  const dp: Int32Array[] = Array.from({ length: n + 1 }, () => new Int32Array(m + 1));
  for (let i = n - 1; i >= 0; i -= 1) {
    for (let j = m - 1; j >= 0; j -= 1) {
      dp[i][j] = base[i] === other[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  const map = new Array<number>(n).fill(-1);
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (base[i] === other[j]) {
      map[i] = j;
      i += 1;
      j += 1;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) {
      i += 1;
    } else {
      j += 1;
    }
  }
  return map;
}

function eqRange(a: string[], theirs: string[]): boolean {
  if (a.length !== theirs.length) {
    return false;
  }
  for (let i = 0; i < a.length; i += 1) {
    if (a[i] !== theirs[i]) {
      return false;
    }
  }
  return true;
}

interface Region {
  conflict: boolean;
  ours: string[];
  base: string[];
  theirs: string[];
}

/** diff3 regions over the base, anchored on lines stable in BOTH sides. */
function diff3Regions(ours: string[], base: string[], theirs: string[]): Region[] {
  const toOurs = matchMap(base, ours);
  const toTheirs = matchMap(base, theirs);
  const anchors: Array<{ o: number; a: number; b: number }> = [{ o: -1, a: -1, b: -1 }];
  for (let oi = 0; oi < base.length; oi += 1) {
    if (toOurs[oi] !== -1 && toTheirs[oi] !== -1) {
      anchors.push({ o: oi, a: toOurs[oi], b: toTheirs[oi] });
    }
  }
  anchors.push({ o: base.length, a: ours.length, b: theirs.length });

  const regions: Region[] = [];
  for (let k = 1; k < anchors.length; k += 1) {
    const prev = anchors[k - 1];
    const cur = anchors[k];
    const baseMid = base.slice(prev.o + 1, cur.o);
    const oursMid = ours.slice(prev.a + 1, cur.a);
    const theirsMid = theirs.slice(prev.b + 1, cur.b);
    if (oursMid.length > 0 || baseMid.length > 0 || theirsMid.length > 0) {
      const oursClean = eqRange(oursMid, baseMid);
      const theirsClean = eqRange(theirsMid, baseMid);
      if (oursClean) {
        regions.push({ conflict: false, ours: theirsMid, base: baseMid, theirs: theirsMid });
      } else if (theirsClean) {
        regions.push({ conflict: false, ours: oursMid, base: baseMid, theirs: theirsMid });
      } else if (eqRange(oursMid, theirsMid)) {
        regions.push({ conflict: false, ours: oursMid, base: baseMid, theirs: theirsMid });
      } else {
        regions.push({ conflict: true, ours: oursMid, base: baseMid, theirs: theirsMid });
      }
    }
    if (cur.o < base.length) {
      regions.push({ conflict: false, ours: [base[cur.o]], base: [base[cur.o]], theirs: [base[cur.o]] });
    }
  }
  return regions;
}

export interface MergeResult {
  conflicts: number;
  bytes: Buffer;
}

export function mergeBlobs(
  oursBuf: Buffer,
  baseBuf: Buffer,
  theirsBuf: Buffer,
  opts: { diff3?: boolean; markerSize?: number; ourLabel?: string; baseLabel?: string; theirLabel?: string } = {},
): MergeResult {
  const ours = splitLines(oursBuf);
  const base = splitLines(baseBuf);
  const theirs = splitLines(theirsBuf);
  const markerSize = opts.markerSize ?? 7;
  const diff3 = opts.diff3 ?? false;
  const ourLabel = opts.ourLabel ?? "";
  const baseLabel = opts.baseLabel ?? "";
  const theirLabel = opts.theirLabel ?? "";

  const regions = diff3Regions(ours, base, theirs);
  const lt = "<".repeat(markerSize);
  const eq = "=".repeat(markerSize);
  const gt = ">".repeat(markerSize);
  const bar = "|".repeat(markerSize);

  const out: string[] = [];
  let conflicts = 0;
  for (const r of regions) {
    if (!r.conflict) {
      out.push(...r.ours);
      continue;
    }
    conflicts += 1;
    out.push(`${lt}${ourLabel ? ` ${ourLabel}` : ""}\n`);
    out.push(...r.ours);
    if (diff3) {
      out.push(`${bar}${baseLabel ? ` ${baseLabel}` : ""}\n`);
      out.push(...r.base);
    }
    out.push(`${eq}\n`);
    out.push(...r.theirs);
    out.push(`${gt}${theirLabel ? ` ${theirLabel}` : ""}\n`);
  }
  return { conflicts, bytes: Buffer.from(out.join(""), "utf8") };
}

export function mergeFile(args: string[]): BackendResult {
  const diff3 = args.includes("--diff3");
  let markerSize = 7;
  for (const a of args) {
    if (a.startsWith("--marker-size=")) {
      markerSize = parseInt(a.slice("--marker-size=".length), 10) || 7;
    }
  }
  const paths = args.slice(1).filter((a) => !a.startsWith("-"));
  const [ourPath, basePath, theirPath] = paths;
  const r = mergeBlobs(fs.readFileSync(ourPath), fs.readFileSync(basePath), fs.readFileSync(theirPath), {
    diff3,
    markerSize,
    ourLabel: ourPath,
    baseLabel: basePath,
    theirLabel: theirPath,
  });
  return { status: r.conflicts, stdout: r.bytes, stderr: "" };
}
