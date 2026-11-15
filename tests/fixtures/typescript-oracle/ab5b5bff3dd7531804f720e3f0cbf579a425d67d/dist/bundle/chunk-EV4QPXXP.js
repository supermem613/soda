import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  bootstrapConfigEntry,
  localConfigValue,
  perfTogglePath
} from "./chunk-3MS64B5W.js";
import {
  acquireIndependentLock,
  carryGuardDir,
  carryJournalPath,
  cloneRepository,
  conflictsPath,
  connectRepository,
  counterPath,
  ensureDir,
  gitInterlockHooksDir,
  initRepository,
  mainGitDir,
  mergeTransactionPath,
  metaPath,
  pendingPath,
  readHeadDirect,
  requireGitBackend,
  resolutionCachePath,
  resolveGitDir,
  resolveRefViaFs,
  reviewSessionsRoot,
  runGitRaw,
  runGitRawAsync,
  runGitStreamAsync,
  scratchIndexPath,
  shelvesRoot,
  statePath,
  streamsPath,
  submitAtomicDir,
  unsubmitGuardDir,
  worktreeDir,
  worktreesRoot
} from "./chunk-5OFI3CXK.js";
import {
  SodaError,
  invalidPendingClName
} from "./chunk-4KH43DDD.js";
import {
  fs,
  getHostFs
} from "./chunk-3HOS3ZNI.js";
import {
  isObjectOrNull,
  isRuntimeNumber,
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/git/ignore.ts
import path from "node:path";
function isEscapedAt(value, index) {
  let backslashes = 0;
  for (let i = index - 1; i >= 0 && value[i] === "\\"; i -= 1) {
    backslashes += 1;
  }
  return backslashes % 2 === 1;
}
function hasUnescapedSlash(value) {
  for (let i = 0; i < value.length; i += 1) {
    if (value[i] === "/" && !isEscapedAt(value, i)) {
      return true;
    }
  }
  return false;
}
function globToRegExp(value) {
  let source = "^";
  for (let i = 0; i < value.length; i += 1) {
    const char = value[i];
    if (char === "\\") {
      if (i + 1 < value.length) {
        source += `\\${value[i + 1]}`;
        i += 1;
      } else {
        source += "\\\\";
      }
    } else if (char === "*") {
      source += "[^/]*";
    } else {
      source += /[\\^$.*+?()[\]{}|]/.test(char) ? `\\${char}` : char;
    }
  }
  return new RegExp(`${source}$`);
}
function parsePattern(rawLine) {
  const line = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
  if (line.trim() === "" || line.startsWith("#")) {
    return null;
  }
  const directoryOnly = line.endsWith("/") && !isEscapedAt(line, line.length - 1);
  const withoutTrailingSlash = directoryOnly ? line.slice(0, -1) : line;
  const anchored = withoutTrailingSlash.startsWith("/") && !isEscapedAt(withoutTrailingSlash, 0);
  const pattern = anchored ? withoutTrailingSlash.slice(1) : withoutTrailingSlash;
  if (pattern.length === 0) {
    return null;
  }
  const hasSlash = hasUnescapedSlash(pattern);
  const match = globToRegExp(pattern);
  if (hasSlash || anchored) {
    return { directoryOnly, match: (relPath) => match.test(relPath) };
  }
  return {
    directoryOnly,
    match: (relPath) => relPath.split("/").some((segment) => match.test(segment))
  };
}
function readPatterns(filePath) {
  try {
    return fs.readFileSync(filePath, "utf8").split("\n").map(parsePattern).filter((pattern) => pattern !== null);
  } catch (error) {
    if (error instanceof Error && "code" in error && error.code === "ENOENT") {
      return [];
    }
    throw error;
  }
}
function createGitIgnoreMatcher(worktreeRoot, gitDir) {
  const patterns = [
    ...readPatterns(path.join(worktreeRoot, ".gitignore")),
    ...readPatterns(path.join(gitDir, "info", "exclude"))
  ];
  return {
    isIgnored(relPath, isDirectory) {
      const parts = relPath.split("/");
      for (let end = parts.length; end > 0; end -= 1) {
        const candidate = parts.slice(0, end).join("/");
        const candidateIsDirectory = end < parts.length || isDirectory;
        for (const pattern of patterns) {
          if (pattern.directoryOnly && !candidateIsDirectory) {
            continue;
          }
          if (pattern.match(candidate)) {
            return true;
          }
        }
      }
      return false;
    }
  };
}

// src/git/indexRead.ts
import path2 from "node:path";
function readIndexPathBlobs(repoRoot) {
  const records = readIndexRecords(repoRoot);
  if (!records) {
    return null;
  }
  return records.filter((entry) => entry.stage === 0 && (Number.parseInt(entry.mode ?? "0", 8) & 61440) !== 57344).map(({ path: relPath, blob, mode }) => ({ path: relPath, blob, mode }));
}
function formatIndexLsFilesS(repoRoot) {
  const records = readIndexRecords(repoRoot);
  if (!records) {
    return null;
  }
  if (records.length === 0) {
    return "";
  }
  return `${records.map((entry) => `${entry.mode ?? "000000"} ${entry.blob} ${entry.stage}	${entry.path}`).join("\n")}
`;
}
function readIndexRecords(repoRoot) {
  let gitDir;
  try {
    gitDir = resolveGitDir(repoRoot);
  } catch {
    return null;
  }
  const indexPath = path2.join(gitDir, "index");
  let buf;
  try {
    buf = fs.readFileSync(indexPath);
  } catch {
    return null;
  }
  if (buf.length < 32) {
    return null;
  }
  if (buf.subarray(0, 4).toString("ascii") !== "DIRC") {
    return null;
  }
  const version = buf.readUInt32BE(4);
  if (version < 2 || version > 4) {
    return null;
  }
  const entryCount = buf.readUInt32BE(8);
  const oidLen = detectOidLength(gitDir, buf, version, entryCount);
  if (oidLen !== 20 && oidLen !== 32) {
    return null;
  }
  const entries = [];
  let offset = 12;
  let previousPath = "";
  for (let i = 0; i < entryCount; i += 1) {
    const start = offset;
    const fixed = 40 + oidLen + 2;
    if (offset + fixed > buf.length) {
      return null;
    }
    const mode = buf.readUInt32BE(offset + 24);
    const oid = buf.subarray(offset + 40, offset + 40 + oidLen).toString("hex");
    const flags = buf.readUInt16BE(offset + 40 + oidLen);
    offset += fixed;
    if (version >= 3 && (flags & 16384) !== 0) {
      if (offset + 2 > buf.length) {
        return null;
      }
      offset += 2;
    }
    const stage = flags >> 12 & 3;
    const nameLenHint = flags & 4095;
    const named = consumeIndexName(buf, offset, start, version, nameLenHint, previousPath);
    if (!named) {
      return null;
    }
    offset = named.offset;
    previousPath = named.path;
    const relPath = named.path;
    if (!relPath || relPath.includes("\0")) {
      return null;
    }
    const modeOct = (mode & 262143).toString(8).padStart(6, "0");
    entries.push({ path: relPath, blob: oid, mode: modeOct, stage });
  }
  return entries;
}
function detectOidLength(gitDir, buf, version, entryCount) {
  try {
    const config = fs.readFileSync(path2.join(gitDir, "config"), "utf8");
    if (/objectformat\s*=\s*sha256/i.test(config)) {
      return 32;
    }
    if (/objectformat\s*=\s*sha1/i.test(config)) {
      return 20;
    }
  } catch {
  }
  if (entryCount === 0) {
    return 20;
  }
  if (probeOidLength(buf, version, entryCount, 20)) {
    return 20;
  }
  if (probeOidLength(buf, version, entryCount, 32)) {
    return 32;
  }
  return -1;
}
function probeOidLength(buf, version, entryCount, oidLen) {
  let offset = 12;
  let previousPath = "";
  for (let i = 0; i < entryCount; i += 1) {
    const start = offset;
    const fixed = 40 + oidLen + 2;
    if (offset + fixed > buf.length) {
      return false;
    }
    const flags = buf.readUInt16BE(offset + 40 + oidLen);
    offset += fixed;
    if (version >= 3 && (flags & 16384) !== 0) {
      if (offset + 2 > buf.length) {
        return false;
      }
      offset += 2;
    }
    const named = consumeIndexName(buf, offset, start, version, flags & 4095, previousPath);
    if (!named) {
      return false;
    }
    offset = named.offset;
    previousPath = named.path;
  }
  return offset + oidLen <= buf.length;
}
function decodeVarint(buf, offset) {
  if (offset >= buf.length) {
    return null;
  }
  let current = buf[offset];
  offset += 1;
  let value = current & 127;
  while ((current & 128) !== 0) {
    value += 1;
    if (value === 0 || value > Number.MAX_SAFE_INTEGER >> 7) {
      return null;
    }
    if (offset >= buf.length) {
      return null;
    }
    current = buf[offset];
    offset += 1;
    value = (value << 7) + (current & 127);
  }
  return { value, offset };
}
function consumeIndexName(buf, offset, start, version, nameLenHint, previousPath) {
  if (version >= 4) {
    const decoded = decodeVarint(buf, offset);
    if (!decoded) {
      return null;
    }
    if (decoded.value > previousPath.length) {
      return null;
    }
    const nul = buf.indexOf(0, decoded.offset);
    if (nul < 0) {
      return null;
    }
    const suffix = buf.subarray(decoded.offset, nul).toString("utf8");
    return {
      path: previousPath.slice(0, previousPath.length - decoded.value) + suffix,
      offset: nul + 1
    };
  }
  let pathBytes;
  let next = offset;
  if (nameLenHint < 4095) {
    if (next + nameLenHint + 1 > buf.length) {
      return null;
    }
    pathBytes = buf.subarray(next, next + nameLenHint);
    if (buf[next + nameLenHint] !== 0) {
      return null;
    }
    next += nameLenHint + 1;
  } else {
    const nul = buf.indexOf(0, next);
    if (nul < 0) {
      return null;
    }
    pathBytes = buf.subarray(next, nul);
    next = nul + 1;
  }
  const pad = (8 - (next - start) % 8) % 8;
  next += pad;
  return { path: pathBytes.toString("utf8"), offset: next };
}

// src/merge/threeWayMerge.ts
import os from "node:os";
import path3 from "node:path";

// src/diff/myers.ts
var MAX_EDIT_DISTANCE = 4096;
function middleSnake(a, b, aLo, aHi, bLo, bHi, vf, vb, offset) {
  const n = aHi - aLo;
  const m = bHi - bLo;
  const delta = n - m;
  const odd = (delta & 1) !== 0;
  const dMax = Math.min(Math.ceil((n + m) / 2), MAX_EDIT_DISTANCE);
  let bestA = -1;
  let bestB = -1;
  let bestReach = -1;
  const lo = offset - dMax - 1;
  const hi = offset + dMax + 1;
  vf.fill(0, lo, hi + 1);
  vb.fill(0, lo, hi + 1);
  for (let d = 0; d <= dMax; d += 1) {
    for (let k = -d; k <= d; k += 2) {
      let x;
      if (k === -d || k !== d && vf[offset + k - 1] < vf[offset + k + 1]) {
        x = vf[offset + k + 1];
      } else {
        x = vf[offset + k - 1] + 1;
      }
      let y = x - k;
      const snakeA = x;
      const snakeB = y;
      while (x < n && y < m && a[aLo + x] === b[bLo + y]) {
        x += 1;
        y += 1;
      }
      vf[offset + k] = x;
      if (x <= n && y >= 0 && y <= m && x + y > bestReach && (x > 0 || y > 0) && (x < n || y < m)) {
        bestReach = x + y;
        bestA = x;
        bestB = y;
      }
      const back = delta - k;
      if (odd && back >= -(d - 1) && back <= d - 1 && x + vb[offset + back] >= n) {
        return { aStart: aLo + snakeA, bStart: bLo + snakeB, aEnd: aLo + x, bEnd: bLo + y };
      }
    }
    for (let k = -d; k <= d; k += 2) {
      let x;
      if (k === -d || k !== d && vb[offset + k - 1] < vb[offset + k + 1]) {
        x = vb[offset + k + 1];
      } else {
        x = vb[offset + k - 1] + 1;
      }
      let y = x - k;
      const snakeA = x;
      const snakeB = y;
      while (x < n && y < m && a[aHi - 1 - x] === b[bHi - 1 - y]) {
        x += 1;
        y += 1;
      }
      vb[offset + k] = x;
      const forward = delta - k;
      if (!odd && forward >= -d && forward <= d && x + vf[offset + forward] >= n) {
        return {
          aStart: aLo + n - x,
          bStart: bLo + m - y,
          aEnd: aLo + n - snakeA,
          bEnd: bLo + m - snakeB
        };
      }
    }
  }
  const splitA = bestReach >= 0 ? bestA : Math.min(1, n);
  const splitB = bestReach >= 0 ? bestB : 0;
  return { aStart: aLo + splitA, bStart: bLo + splitB, aEnd: aLo + splitA, bEnd: bLo + splitB };
}
function diffMinimal(a, b) {
  const ops = [];
  if (a.length === 0 && b.length === 0) {
    return ops;
  }
  const span = a.length + b.length;
  const offset = span + 1;
  const vf = new Int32Array(2 * span + 3);
  const vb = new Int32Array(2 * span + 3);
  const stack = [{ kind: "split", aLo: 0, aHi: a.length, bLo: 0, bHi: b.length }];
  while (stack.length > 0) {
    const item = (
      /* SAFETY: asserted as Item. */
      stack.pop()
    );
    if (item.kind === "run") {
      for (let i = 0; i < item.count; i += 1) {
        ops.push(item.op);
      }
      continue;
    }
    let { aLo, aHi, bLo, bHi } = item;
    let prefix = 0;
    while (aLo < aHi && bLo < bHi && a[aLo] === b[bLo]) {
      prefix += 1;
      aLo += 1;
      bLo += 1;
    }
    let suffix = 0;
    while (aHi > aLo && bHi > bLo && a[aHi - 1] === b[bHi - 1]) {
      suffix += 1;
      aHi -= 1;
      bHi -= 1;
    }
    for (let i = 0; i < prefix; i += 1) {
      ops.push("=");
    }
    if (suffix > 0) {
      stack.push({ kind: "run", op: "=", count: suffix });
    }
    if (aLo === aHi) {
      if (bHi > bLo) {
        stack.push({ kind: "run", op: "+", count: bHi - bLo });
      }
      continue;
    }
    if (bLo === bHi) {
      stack.push({ kind: "run", op: "-", count: aHi - aLo });
      continue;
    }
    const snake = middleSnake(a, b, aLo, aHi, bLo, bHi, vf, vb, offset);
    stack.push({ kind: "split", aLo: snake.aEnd, aHi, bLo: snake.bEnd, bHi });
    if (snake.aEnd > snake.aStart) {
      stack.push({ kind: "run", op: "=", count: snake.aEnd - snake.aStart });
    }
    stack.push({ kind: "split", aLo, aHi: snake.aStart, bLo, bHi: snake.bStart });
  }
  return ops;
}
function diffTokens(a, b) {
  const ops = [];
  const aLen = a.length;
  const bLen = b.length;
  let head = 0;
  while (head < aLen && head < bLen && a[head] === b[head]) {
    head += 1;
  }
  let tail = 0;
  while (tail < aLen - head && tail < bLen - head && a[aLen - 1 - tail] === b[bLen - 1 - tail]) {
    tail += 1;
  }
  for (let i2 = 0; i2 < head; i2 += 1) {
    ops.push("=");
  }
  const aMid = a.slice(head, aLen - tail);
  const bMid = b.slice(head, bLen - tail);
  const inA = new Set(aMid);
  const inB = new Set(bMid);
  const aKeep = [];
  for (const token of aMid) {
    if (inB.has(token)) {
      aKeep.push(token);
    }
  }
  const bKeep = [];
  for (const token of bMid) {
    if (inA.has(token)) {
      bKeep.push(token);
    }
  }
  let i = 0;
  let j = 0;
  for (const op of diffMinimal(aKeep, bKeep)) {
    if (op !== "+") {
      while (i < aMid.length && !inB.has(aMid[i])) {
        ops.push("-");
        i += 1;
      }
    }
    if (op !== "-") {
      while (j < bMid.length && !inA.has(bMid[j])) {
        ops.push("+");
        j += 1;
      }
    }
    ops.push(op);
    if (op !== "+") {
      i += 1;
    }
    if (op !== "-") {
      j += 1;
    }
  }
  while (i < aMid.length) {
    ops.push("-");
    i += 1;
  }
  while (j < bMid.length) {
    ops.push("+");
    j += 1;
  }
  for (let k = 0; k < tail; k += 1) {
    ops.push("=");
  }
  return ops;
}

// src/git/mergefile.ts
function splitLines(buf) {
  const s = buf.toString("utf8");
  if (s.length === 0) {
    return [];
  }
  const out = [];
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
function matchMap(base, other) {
  const map = new Array(base.length).fill(-1);
  let i = 0;
  let j = 0;
  for (const op of diffTokens(base, other)) {
    if (op === "=") {
      map[i] = j;
      i += 1;
      j += 1;
    } else if (op === "-") {
      i += 1;
    } else {
      j += 1;
    }
  }
  return map;
}
function eqRange(a, theirs) {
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
function diff3Regions(ours, base, theirs) {
  const toOurs = matchMap(base, ours);
  const toTheirs = matchMap(base, theirs);
  const anchors = [{ o: -1, a: -1, b: -1 }];
  for (let oi = 0; oi < base.length; oi += 1) {
    if (toOurs[oi] !== -1 && toTheirs[oi] !== -1) {
      anchors.push({ o: oi, a: toOurs[oi], b: toTheirs[oi] });
    }
  }
  anchors.push({ o: base.length, a: ours.length, b: theirs.length });
  const regions = [];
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
function mergeBlobs(oursBuf, baseBuf, theirsBuf, opts = {}) {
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
  const out = [];
  let conflicts = 0;
  for (const r of regions) {
    if (!r.conflict) {
      out.push(...r.ours);
      continue;
    }
    conflicts += 1;
    out.push(`${lt}${ourLabel ? ` ${ourLabel}` : ""}
`);
    out.push(...r.ours);
    if (diff3) {
      out.push(`${bar}${baseLabel ? ` ${baseLabel}` : ""}
`);
      out.push(...r.base);
    }
    out.push(`${eq}
`);
    out.push(...r.theirs);
    out.push(`${gt}${theirLabel ? ` ${theirLabel}` : ""}
`);
  }
  return { conflicts, bytes: Buffer.from(out.join(""), "utf8") };
}
function mergeFile(args) {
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
    theirLabel: theirPath
  });
  return { status: r.conflicts, stdout: r.bytes, stderr: "" };
}

// src/merge/threeWayMerge.ts
var MARKER_CHARS = /* @__PURE__ */ new Set(["<", "|", "=", ">"]);
function longestMarkerRun(buf) {
  let max = 0;
  for (const line of buf.toString("utf8").split("\n")) {
    const ch = line[0];
    if (ch === void 0 || !MARKER_CHARS.has(ch)) {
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
function markerSizeForBlobs(sides) {
  let longest = 0;
  for (const side of sides) {
    const run = longestMarkerRun(side);
    if (run > longest) {
      longest = run;
    }
  }
  return Math.max(7, longest + 1);
}
function threeWayMergeBlob(_repoRoot, ours, base, theirs, opts = {}) {
  const dir = fs.mkdtempSync(path3.join(os.tmpdir(), "sd-carry-"));
  try {
    const ourPath = path3.join(dir, "ours");
    const basePath = path3.join(dir, "base");
    const theirPath = path3.join(dir, "theirs");
    fs.writeFileSync(ourPath, ours);
    fs.writeFileSync(basePath, base);
    fs.writeFileSync(theirPath, theirs);
    const markerSize = markerSizeForBlobs([ours, base, theirs]);
    const args = ["merge-file", "-p"];
    if (opts.diff3) {
      args.push("--diff3");
    }
    if (markerSize > 7) {
      args.push(`--marker-size=${markerSize}`);
    }
    args.push(ourPath, basePath, theirPath);
    const r = mergeFile(args);
    return { clean: r.status === 0, bytes: r.stdout, markerSize };
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

// src/merge/mergeTips.ts
function buffersEqual(a, b) {
  if (a === null || b === null) {
    return a === b;
  }
  return a.equals(b);
}
function mergeTips(repoRoot, sides) {
  const { base, ours, theirs } = sides;
  if (ours === null) {
    if (!(theirs !== null && !buffersEqual(theirs, base))) {
      return { kind: "clean-delete" };
    }
  } else if (base === null) {
    if (!(theirs !== null && !buffersEqual(ours, theirs))) {
      return { kind: "clean-write", bytes: ours };
    }
  } else if (buffersEqual(base, theirs)) {
    return { kind: "clean-write", bytes: ours };
  } else {
    const merged = threeWayMergeBlob(repoRoot, ours, base, theirs ?? Buffer.alloc(0));
    if (merged.clean) {
      return { kind: "clean-write", bytes: merged.bytes };
    }
  }
  const markers = threeWayMergeBlob(
    repoRoot,
    ours ?? Buffer.alloc(0),
    base ?? Buffer.alloc(0),
    theirs ?? Buffer.alloc(0)
  );
  return { kind: "conflict", markerBytes: markers.bytes };
}

// src/merge/mergeCommits.ts
import crypto2 from "node:crypto";

// src/git/plumbing.ts
import path6 from "node:path";
import { StringDecoder } from "node:string_decoder";

// src/git/caseCollision.ts
function posixDir(p) {
  const i = p.lastIndexOf("/");
  return i < 0 ? "" : p.slice(0, i);
}
function parseCaseCollisions(entries) {
  const groups = /* @__PURE__ */ new Map();
  for (const entry of entries) {
    const key2 = entry.path.toLowerCase();
    const bucket = groups.get(key2);
    if (bucket) {
      bucket.push(entry);
    } else {
      groups.set(key2, [entry]);
    }
  }
  const collisions = [];
  for (const [lowerKey, variants] of groups) {
    const distinctPaths = new Set(variants.map((v) => v.path));
    if (distinctPaths.size < 2) {
      continue;
    }
    const sorted = [...variants].sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0);
    collisions.push({ dir: posixDir(sorted[0].path), lowerKey, variants: sorted });
  }
  collisions.sort((a, b) => a.lowerKey < b.lowerKey ? -1 : a.lowerKey > b.lowerKey ? 1 : 0);
  return collisions;
}

// src/git/indexWrite.ts
import crypto from "node:crypto";
import path4 from "node:path";
function writeFullIndexViaFs(repoRoot, entriesIn) {
  if (requireGitBackend().hasRepo?.(repoRoot) === true) {
    return null;
  }
  let gitDir;
  try {
    gitDir = resolveGitDir(repoRoot);
  } catch {
    return null;
  }
  try {
    const config = fs.readFileSync(path4.join(gitDir, "config"), "utf8");
    if (/objectformat\s*=\s*sha256/i.test(config)) {
      return null;
    }
  } catch {
  }
  const oidLen = 20;
  const skipWorktreeBit = 16384;
  const entries = [];
  for (const e of entriesIn) {
    if (!e.path || e.path.includes("\0") || path4.isAbsolute(e.path) || e.path.includes("\\")) {
      return null;
    }
    const oid = Buffer.from(e.oidHex.toLowerCase(), "hex");
    if (oid.length !== oidLen) {
      return null;
    }
    const stats = statForIndex(path4.join(repoRoot, e.path));
    entries.push({
      ctimeSec: stats.ctimeSec,
      ctimeNsec: stats.ctimeNsec,
      mtimeSec: stats.mtimeSec,
      mtimeNsec: stats.mtimeNsec,
      dev: stats.dev,
      ino: stats.ino,
      mode: e.mode >>> 0,
      uid: stats.uid,
      gid: stats.gid,
      size: stats.size,
      oid,
      stage: 0,
      path: e.path,
      flagsExtra: e.skipWorktree ? skipWorktreeBit : 0
    });
  }
  entries.sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0);
  return commitIndexBytes(gitDir, entries, oidLen);
}
function applyIndexInfoViaFs(repoRoot, indexInfo) {
  if (requireGitBackend().hasRepo?.(repoRoot) === true) {
    return null;
  }
  let gitDir;
  try {
    gitDir = resolveGitDir(repoRoot);
  } catch {
    return null;
  }
  try {
    const config = fs.readFileSync(path4.join(gitDir, "config"), "utf8");
    if (/objectformat\s*=\s*sha256/i.test(config)) {
      return null;
    }
  } catch {
  }
  const indexPath = path4.join(gitDir, "index");
  let buf;
  try {
    buf = fs.readFileSync(indexPath);
  } catch {
    return null;
  }
  if (buf.length < 32 || buf.subarray(0, 4).toString("ascii") !== "DIRC") {
    return null;
  }
  const version = buf.readUInt32BE(4);
  if (version < 2 || version > 4) {
    return null;
  }
  const entryCount = buf.readUInt32BE(8);
  const oidLen = 20;
  if (!probeEntries(buf, version, entryCount, oidLen)) {
    return null;
  }
  const parsed = parseEntries(buf, version, entryCount, oidLen);
  if (!parsed) {
    return null;
  }
  if (parsed.entries.some((e) => e.stage !== 0)) {
    return null;
  }
  const byPath = /* @__PURE__ */ new Map();
  for (const e of parsed.entries) {
    byPath.set(e.path, e);
  }
  for (const rawLine of indexInfo.split(/\r?\n/)) {
    const line = rawLine.trimEnd();
    if (!line) {
      continue;
    }
    const tab = line.indexOf("	");
    if (tab < 0) {
      return null;
    }
    const meta = line.slice(0, tab).trim();
    const relPath = line.slice(tab + 1);
    if (!relPath || relPath.includes("\0") || path4.isAbsolute(relPath) || relPath.includes("\\")) {
      return null;
    }
    const m = meta.match(/^(\d+) ([0-9a-f]{40})$/i);
    if (!m) {
      return null;
    }
    const modeNum = Number.parseInt(m[1], 8);
    const oidHex = m[2].toLowerCase();
    if (modeNum === 0) {
      byPath.delete(relPath);
      continue;
    }
    if (!Number.isFinite(modeNum) || modeNum <= 0) {
      return null;
    }
    const oid = Buffer.from(oidHex, "hex");
    if (oid.length !== oidLen) {
      return null;
    }
    const prev = byPath.get(relPath);
    const stats = statForIndex(path4.join(repoRoot, relPath));
    byPath.set(relPath, {
      ctimeSec: stats.ctimeSec,
      ctimeNsec: stats.ctimeNsec,
      mtimeSec: stats.mtimeSec,
      mtimeNsec: stats.mtimeNsec,
      dev: stats.dev,
      ino: stats.ino,
      mode: modeNum >>> 0,
      uid: stats.uid,
      gid: stats.gid,
      size: stats.size,
      oid,
      stage: 0,
      path: relPath,
      // Preserve assume-unchanged / skip-worktree when rewriting an existing path.
      flagsExtra: prev?.flagsExtra ?? 0
    });
  }
  const ordered = [...byPath.values()].sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0);
  return commitIndexBytes(gitDir, ordered, oidLen);
}
function commitIndexBytes(gitDir, ordered, oidLen) {
  const indexPath = path4.join(gitDir, "index");
  const lockPath = `${indexPath}.lock`;
  const needsV3 = ordered.some((e) => (e.flagsExtra & 65535) !== 0);
  const outVersion = needsV3 ? 3 : 2;
  const body = serializeEntries(ordered, outVersion, oidLen);
  const header = Buffer.alloc(12);
  header.write("DIRC", 0, 4, "ascii");
  header.writeUInt32BE(outVersion, 4);
  header.writeUInt32BE(ordered.length, 8);
  const withoutChecksum = Buffer.concat([header, body]);
  const checksum = crypto.createHash("sha1").update(withoutChecksum).digest();
  const next = Buffer.concat([withoutChecksum, checksum]);
  try {
    const fd = fs.openSync(lockPath, "wx");
    try {
      fs.writeSync(fd, next);
      fs.fsyncSync(fd);
    } finally {
      fs.closeSync(fd);
    }
    fs.renameSync(lockPath, indexPath);
    return { status: 0, stdout: "", stderr: "" };
  } catch {
    try {
      fs.unlinkSync(lockPath);
    } catch {
    }
    return null;
  }
}
function probeEntries(buf, version, entryCount, oidLen) {
  let offset = 12;
  for (let i = 0; i < entryCount; i += 1) {
    const start = offset;
    const fixed = 40 + oidLen + 2;
    if (offset + fixed > buf.length) {
      return false;
    }
    const flags = buf.readUInt16BE(offset + 40 + oidLen);
    offset += fixed;
    if (version >= 3 && (flags & 16384) !== 0) {
      if (offset + 2 > buf.length) {
        return false;
      }
      offset += 2;
    }
    const nameLenHint = flags & 4095;
    if (nameLenHint < 4095) {
      if (offset + nameLenHint + 1 > buf.length || buf[offset + nameLenHint] !== 0) {
        return false;
      }
      offset += nameLenHint + 1;
    } else {
      const nul = buf.indexOf(0, offset);
      if (nul < 0) {
        return false;
      }
      offset = nul + 1;
    }
    offset += (8 - (offset - start) % 8) % 8;
  }
  return offset + oidLen <= buf.length;
}
function parseEntries(buf, version, entryCount, oidLen) {
  const entries = [];
  let offset = 12;
  for (let i = 0; i < entryCount; i += 1) {
    const start = offset;
    const fixed = 40 + oidLen + 2;
    if (offset + fixed > buf.length) {
      return null;
    }
    const ctimeSec = buf.readUInt32BE(offset);
    const ctimeNsec = buf.readUInt32BE(offset + 4);
    const mtimeSec = buf.readUInt32BE(offset + 8);
    const mtimeNsec = buf.readUInt32BE(offset + 12);
    const dev = buf.readUInt32BE(offset + 16);
    const ino = buf.readUInt32BE(offset + 20);
    const mode = buf.readUInt32BE(offset + 24);
    const uid = buf.readUInt32BE(offset + 28);
    const gid = buf.readUInt32BE(offset + 32);
    const size = buf.readUInt32BE(offset + 36);
    const oid = Buffer.from(buf.subarray(offset + 40, offset + 40 + oidLen));
    const flags = buf.readUInt16BE(offset + 40 + oidLen);
    offset += fixed;
    let flagsExtra = 0;
    if (version >= 3 && (flags & 16384) !== 0) {
      if (offset + 2 > buf.length) {
        return null;
      }
      flagsExtra = buf.readUInt16BE(offset);
      offset += 2;
    }
    const stage = flags >> 12 & 3;
    const nameLenHint = flags & 4095;
    let pathBytes;
    if (nameLenHint < 4095) {
      if (offset + nameLenHint + 1 > buf.length || buf[offset + nameLenHint] !== 0) {
        return null;
      }
      pathBytes = buf.subarray(offset, offset + nameLenHint);
      offset += nameLenHint + 1;
    } else {
      const nul = buf.indexOf(0, offset);
      if (nul < 0) {
        return null;
      }
      pathBytes = buf.subarray(offset, nul);
      offset = nul + 1;
    }
    offset += (8 - (offset - start) % 8) % 8;
    const relPath = pathBytes.toString("utf8");
    if (!relPath) {
      return null;
    }
    entries.push({
      ctimeSec,
      ctimeNsec,
      mtimeSec,
      mtimeNsec,
      dev,
      ino,
      mode,
      uid,
      gid,
      size,
      oid,
      stage,
      path: relPath,
      flagsExtra
    });
  }
  return { entries };
}
function serializeEntries(entries, version, oidLen) {
  const chunks = [];
  for (const e of entries) {
    const pathBytes = Buffer.from(e.path, "utf8");
    const nameLen = pathBytes.length;
    const nameLenHint = nameLen < 4095 ? nameLen : 4095;
    const extended = version >= 3 && e.flagsExtra !== 0;
    let flags = (e.stage & 3) << 12 | nameLenHint;
    if (extended) {
      flags |= 16384;
    }
    const fixed = Buffer.alloc(40 + oidLen + 2);
    fixed.writeUInt32BE(e.ctimeSec >>> 0, 0);
    fixed.writeUInt32BE(e.ctimeNsec >>> 0, 4);
    fixed.writeUInt32BE(e.mtimeSec >>> 0, 8);
    fixed.writeUInt32BE(e.mtimeNsec >>> 0, 12);
    fixed.writeUInt32BE(e.dev >>> 0, 16);
    fixed.writeUInt32BE(e.ino >>> 0, 20);
    fixed.writeUInt32BE(e.mode >>> 0, 24);
    fixed.writeUInt32BE(e.uid >>> 0, 28);
    fixed.writeUInt32BE(e.gid >>> 0, 32);
    fixed.writeUInt32BE(e.size >>> 0, 36);
    e.oid.copy(fixed, 40, 0, oidLen);
    fixed.writeUInt16BE(flags, 40 + oidLen);
    const parts = [fixed];
    if (extended) {
      const ext = Buffer.alloc(2);
      ext.writeUInt16BE(e.flagsExtra & 65535, 0);
      parts.push(ext);
    }
    parts.push(pathBytes, Buffer.from([0]));
    let entry = Buffer.concat(parts);
    const pad = (8 - entry.length % 8) % 8;
    if (pad) {
      entry = Buffer.concat([entry, Buffer.alloc(pad)]);
    }
    chunks.push(entry);
  }
  return Buffer.concat(chunks);
}
function statForIndex(absPath) {
  try {
    const st = fs.statSync(absPath);
    const ctimeMs = st.ctimeMs;
    const mtimeMs = st.mtimeMs;
    return {
      ctimeSec: Math.floor(ctimeMs / 1e3) >>> 0,
      ctimeNsec: Math.floor(ctimeMs % 1e3 * 1e6) >>> 0,
      mtimeSec: Math.floor(mtimeMs / 1e3) >>> 0,
      mtimeNsec: Math.floor(mtimeMs % 1e3 * 1e6) >>> 0,
      dev: Number(st.dev) >>> 0,
      ino: Number(st.ino) >>> 0,
      uid: Number(st.uid) >>> 0,
      gid: Number(st.gid) >>> 0,
      size: Number(st.size) >>> 0
    };
  } catch {
    return {
      ctimeSec: 0,
      ctimeNsec: 0,
      mtimeSec: 0,
      mtimeNsec: 0,
      dev: 0,
      ino: 0,
      uid: 0,
      gid: 0,
      size: 0
    };
  }
}

// src/git/objectdb.ts
import path5 from "node:path";
import zlib from "node:zlib";
function readLoose(gitDir, oid) {
  const file = path5.join(gitDir, "objects", oid.slice(0, 2), oid.slice(2));
  if (!fs.existsSync(file)) {
    return null;
  }
  const stored = zlib.inflateSync(fs.readFileSync(file));
  const nul = stored.indexOf(0);
  const header = stored.toString("utf8", 0, nul);
  const sp = header.indexOf(" ");
  const type = (
    /* SAFETY: asserted as GitObjectType. */
    header.slice(0, sp)
  );
  return { type, body: stored.subarray(nul + 1) };
}
function writeLoose(gitDir, oid, type, body) {
  const dir = path5.join(gitDir, "objects", oid.slice(0, 2));
  const file = path5.join(dir, oid.slice(2));
  if (fs.existsSync(file)) {
    return;
  }
  const stored = Buffer.concat([Buffer.from(`${type} ${body.length}\0`, "utf8"), body]);
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(file, zlib.deflateSync(stored));
}
function readRef(gitDir, refname) {
  const file = path5.join(gitDir, refname);
  if (fs.existsSync(file)) {
    const raw = fs.readFileSync(file, "utf8").trim();
    if (raw.startsWith("ref: ")) {
      return readRef(gitDir, raw.slice(5).trim());
    }
    return /^[0-9a-f]{40}$/.test(raw) ? raw : null;
  }
  const packed = path5.join(gitDir, "packed-refs");
  if (fs.existsSync(packed)) {
    for (const line of fs.readFileSync(packed, "utf8").split("\n")) {
      const m = line.match(/^([0-9a-f]{40}) (.+)$/);
      if (m && m[2] === refname) {
        return m[1];
      }
    }
  }
  return null;
}

// src/git/objects.ts
import { createHash } from "node:crypto";
function hashObject(type, body, objectFormat = "sha1") {
  const header = Buffer.from(`${type} ${body.length}\0`, "utf8");
  const stored = Buffer.concat([header, body]);
  const oid = createHash(objectFormat === "sha256" ? "sha256" : "sha1").update(stored).digest("hex");
  return { oid, stored };
}
function hashBlob(content, objectFormat = "sha1") {
  return hashObject("blob", content, objectFormat).oid;
}
function buildTree(entries, objectFormat = "sha1") {
  const sortKey = (e) => Buffer.from(e.mode === "40000" ? `${e.name}/` : e.name, "utf8");
  const sorted = [...entries].sort((a, b) => Buffer.compare(sortKey(a), sortKey(b)));
  const parts = [];
  for (const e of sorted) {
    parts.push(Buffer.from(`${e.mode} ${e.name}\0`, "utf8"));
    parts.push(Buffer.from(e.oid, "hex"));
  }
  const body = Buffer.concat(parts);
  return { oid: hashObject("tree", body, objectFormat).oid, body };
}
function identityLine(id) {
  return `${id.name} <${id.email}> ${id.when} ${id.tz}`;
}
function buildCommit(input, objectFormat = "sha1") {
  const lines = [`tree ${input.tree}`];
  for (const p of input.parents) {
    lines.push(`parent ${p}`);
  }
  lines.push(`author ${identityLine(input.author)}`);
  lines.push(`committer ${identityLine(input.committer)}`);
  lines.push("");
  lines.push(input.message);
  const body = Buffer.from(lines.join("\n"), "utf8");
  return { oid: hashObject("commit", body, objectFormat).oid, body };
}

// src/git/plumbing.ts
function git(args, opts) {
  const stdin = isRuntimeString(opts.stdin) ? Buffer.from(opts.stdin, "utf8") : opts.stdin;
  const r = runGitRaw(args, { cwd: opts.cwd, stdin, env: opts.env });
  return {
    status: r.status,
    stdout: r.stdout.toString("utf8"),
    stderr: r.stderr
  };
}
var lsTreeRecursiveZCache = /* @__PURE__ */ new Map();
function lsTreeRecursiveZCached(ref, cwd) {
  const key2 = `${cwd}\0${ref}`;
  const cached = lsTreeRecursiveZCache.get(key2);
  if (cached !== void 0) {
    return { status: 0, stdout: cached, stderr: "" };
  }
  const viaFs = lsTreeRecursiveZViaLoose(ref, cwd);
  if (viaFs) {
    if (viaFs.status === 0) {
      lsTreeRecursiveZCache.set(key2, viaFs.stdout);
    }
    return viaFs;
  }
  const result = git(["ls-tree", "-r", "-z", ref], { cwd });
  if (result.status === 0) {
    lsTreeRecursiveZCache.set(key2, result.stdout);
  }
  return result;
}
function lsTreeRecursiveZViaLoose(ref, cwd) {
  if (!CONCRETE_OBJECT_ID.test(ref)) {
    const resolved = revParse(ref, cwd);
    if (!resolved || !CONCRETE_OBJECT_ID.test(resolved)) {
      return null;
    }
    ref = resolved;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return null;
  }
  let gitDir;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return null;
  }
  const lines = [];
  if (!appendLsTreeRecursive(gitDir, ref.toLowerCase(), "", lines)) {
    return null;
  }
  return { status: 0, stdout: lines.length > 0 ? `${lines.join("\0")}\0` : "", stderr: "" };
}
function appendLsTreeRecursive(gitDir, commitOrTree, prefix, lines) {
  let treeOid = commitOrTree;
  if (prefix === "") {
    const commit = readLoose(gitDir, commitOrTree);
    if (!commit) {
      return false;
    }
    if (commit.type === "commit") {
      const treeMatch = commit.body.toString("utf8").match(/^tree ([0-9a-f]{40,64})/m);
      if (!treeMatch) {
        return false;
      }
      treeOid = treeMatch[1];
    } else if (commit.type !== "tree") {
      return false;
    } else {
      treeOid = commitOrTree;
    }
  }
  const tree = readLoose(gitDir, treeOid.toLowerCase());
  if (!tree || tree.type !== "tree") {
    return false;
  }
  const oidByteLen = treeOid.length / 2;
  if (oidByteLen !== 20 && oidByteLen !== 32) {
    return false;
  }
  let offset = 0;
  const body = tree.body;
  while (offset < body.length) {
    const sp = body.indexOf(32, offset);
    if (sp < 0) {
      return false;
    }
    const mode = body.toString("utf8", offset, sp);
    const nul = body.indexOf(0, sp + 1);
    if (nul < 0 || nul + 1 + oidByteLen > body.length) {
      return false;
    }
    const name = body.toString("utf8", sp + 1, nul);
    const hash = body.subarray(nul + 1, nul + 1 + oidByteLen).toString("hex");
    offset = nul + 1 + oidByteLen;
    const rel = prefix ? `${prefix}/${name}` : name;
    if (mode === "40000" || mode === "040000") {
      if (!appendLsTreeRecursive(gitDir, hash, rel, lines)) {
        return false;
      }
    } else {
      const normalizedMode = mode === "40000" ? "040000" : mode.length < 6 ? mode.padStart(6, "0") : mode;
      const type = mode === "160000" ? "commit" : "blob";
      lines.push(`${normalizedMode} ${type} ${hash}	${rel}`);
    }
  }
  return true;
}
async function gitAsync(args, opts) {
  const stdin = isRuntimeString(opts.stdin) ? Buffer.from(opts.stdin, "utf8") : opts.stdin;
  const r = await runGitRawAsync(args, { cwd: opts.cwd, stdin, env: opts.env });
  return {
    status: r.status,
    stdout: r.stdout.toString("utf8"),
    stderr: r.stderr
  };
}
async function gitStreamAsync(args, opts, onText) {
  const stdin = isRuntimeString(opts.stdin) ? Buffer.from(opts.stdin, "utf8") : opts.stdin;
  const decoder = new StringDecoder("utf8");
  const result = await runGitStreamAsync(args, { cwd: opts.cwd, stdin, env: opts.env }, (chunk) => {
    const text = decoder.write(chunk);
    if (text.length > 0) {
      onText(text);
    }
  });
  const tail = decoder.end();
  if (tail.length > 0) {
    onText(tail);
  }
  return result;
}
function gitBuf(args, opts) {
  const stdin = isRuntimeString(opts.stdin) ? Buffer.from(opts.stdin, "utf8") : opts.stdin;
  const r = runGitRaw(args, { cwd: opts.cwd, stdin, env: opts.env });
  return {
    status: r.status,
    stdout: r.stdout,
    stderr: r.stderr
  };
}
async function gitBufAsync(args, opts) {
  const stdin = isRuntimeString(opts.stdin) ? Buffer.from(opts.stdin, "utf8") : opts.stdin;
  const r = await runGitRawAsync(args, { cwd: opts.cwd, stdin, env: opts.env });
  return {
    status: r.status,
    stdout: r.stdout,
    stderr: r.stderr
  };
}
function hashObjectStdin(content, cwd) {
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const oid = hashBlob(content);
      writeLoose(mainGitDir(cwd), oid, "blob", content);
      return oid;
    } catch {
    }
  }
  const r = gitBuf(["hash-object", "-w", "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}
function assertRepoRelativePath(repoRelPath) {
  if (repoRelPath === "" || path6.isAbsolute(repoRelPath) || repoRelPath.includes("\\") || repoRelPath.includes("\0")) {
    throw new Error(`invalid repo-relative git path: ${JSON.stringify(repoRelPath)}`);
  }
}
function hashObjectForPath(content, cwd, repoRelPath) {
  assertRepoRelativePath(repoRelPath);
  const r = gitBuf(["hash-object", "-w", `--path=${repoRelPath}`, "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed for ${repoRelPath}: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}
function hashObjectWriteBatch(repoRelPaths, cwd) {
  if (repoRelPaths.length === 0) {
    return [];
  }
  for (const p of repoRelPaths) {
    assertRepoRelativePath(p);
  }
  const r = gitBuf(["hash-object", "-w", "--stdin-paths"], { cwd, stdin: repoRelPaths.join("\n") + "\n" });
  if (r.status !== 0) {
    throw new Error(`git hash-object --stdin-paths failed: ${r.stderr}`);
  }
  const oids = r.stdout.toString("utf8").split("\n").map((s) => s.trim()).filter(Boolean);
  if (oids.length !== repoRelPaths.length) {
    throw new Error(`git hash-object --stdin-paths returned ${oids.length} oids for ${repoRelPaths.length} paths`);
  }
  return oids;
}
async function hashObjectWriteBatchAsync(repoRelPaths, cwd) {
  if (repoRelPaths.length === 0) {
    return [];
  }
  for (const p of repoRelPaths) {
    assertRepoRelativePath(p);
  }
  const r = await gitBufAsync(["hash-object", "-w", "--stdin-paths"], { cwd, stdin: repoRelPaths.join("\n") + "\n" });
  if (r.status !== 0) {
    throw new Error(`git hash-object --stdin-paths failed: ${r.stderr}`);
  }
  const oids = r.stdout.toString("utf8").split("\n").map((s) => s.trim()).filter(Boolean);
  if (oids.length !== repoRelPaths.length) {
    throw new Error(`git hash-object --stdin-paths returned ${oids.length} oids for ${repoRelPaths.length} paths`);
  }
  return oids;
}
function hashObjectNoWrite(content, _cwd) {
  return hashBlob(content);
}
function assertHashObjectBatchPath(repoRelPath) {
  if (repoRelPath === "" || path6.isAbsolute(repoRelPath) || repoRelPath.includes("\\") || repoRelPath.includes("\0") || repoRelPath.includes("\r") || repoRelPath.includes("\n") || repoRelPath.startsWith('"') || repoRelPath.split("/").some((segment) => segment === "" || segment === "." || segment === "..")) {
    throw new Error(`invalid hash-object batch path: ${JSON.stringify(repoRelPath)}`);
  }
}
function hashObjectNoWriteBatch(repoRelPaths, cwd) {
  if (repoRelPaths.length === 0) {
    return [];
  }
  for (const repoRelPath of repoRelPaths) {
    assertHashObjectBatchPath(repoRelPath);
  }
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    const raw = worktreeBlobHashIsRaw(cwd);
    const autocrlfOnly = !raw && canInProcessAutocrlfClean(cwd);
    const simpleAttrs = !raw && !autocrlfOnly && canHashWorktreeInProcess(cwd);
    if (raw || autocrlfOnly || simpleAttrs) {
      try {
        return repoRelPaths.map((rel) => {
          const abs = path6.join(cwd, ...rel.split("/"));
          const bytes = fs.readFileSync(abs);
          if (raw && !simpleAttrs) {
            return hashBlob(bytes);
          }
          if (autocrlfOnly) {
            return hashBlob(autocrlfCleanBytes(bytes));
          }
          const oid = hashWorktreeForCleanCompare(cwd, bytes, rel);
          if (oid === null) {
            throw new Error("in-process clean hash unsupported");
          }
          return oid;
        });
      } catch {
      }
    }
  }
  const r = gitBuf(["hash-object", "--stdin-paths"], {
    cwd,
    stdin: `${repoRelPaths.join("\n")}
`
  });
  if (r.status !== 0) {
    throw new Error(`git hash-object --stdin-paths failed: ${r.stderr}`);
  }
  const lines = r.stdout.toString("utf8").split(/\r?\n/);
  if (lines.at(-1) === "") {
    lines.pop();
  }
  const objectIdPattern = /^[0-9a-f]{40}(?:[0-9a-f]{24})?$/;
  if (lines.length !== repoRelPaths.length || lines.some((line) => !objectIdPattern.test(line))) {
    throw new Error(`git hash-object --stdin-paths returned ${lines.length} valid oids for ${repoRelPaths.length} paths`);
  }
  return lines;
}
function hashObjectWrite(content, cwd) {
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const oid = hashBlob(content);
      writeLoose(mainGitDir(cwd), oid, "blob", content);
      return oid;
    } catch {
    }
  }
  const r = gitBuf(["hash-object", "-w", "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}
function hashObjectForPathNoWrite(content, cwd, repoRelPath) {
  assertRepoRelativePath(repoRelPath);
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    const via = hashWorktreeForCleanCompare(cwd, content, repoRelPath);
    if (via !== null) {
      return via;
    }
  }
  const r = gitBuf(["hash-object", `--path=${repoRelPath}`, "--stdin"], { cwd, stdin: content });
  if (r.status !== 0) {
    throw new Error(`git hash-object failed for ${repoRelPath}: ${r.stderr}`);
  }
  return r.stdout.toString("utf8").trim();
}
function canInProcessAutocrlfClean(repoRoot) {
  const autocrlf = (bootstrapConfigEntry(repoRoot, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  if (autocrlf !== "true" && autocrlf !== "input") {
    return false;
  }
  const eol = (bootstrapConfigEntry(repoRoot, "core.eol")?.value ?? "").trim().toLowerCase();
  if (eol !== "" && eol !== "native" && eol !== "lf") {
    return false;
  }
  let gitDir;
  try {
    gitDir = mainGitDir(repoRoot);
  } catch {
    return false;
  }
  if (fs.existsSync(path6.join(repoRoot, ".gitattributes"))) {
    return false;
  }
  if (fs.existsSync(path6.join(gitDir, "info", "attributes"))) {
    return false;
  }
  return true;
}
function autocrlfCleanBytes(content) {
  const probe = content.subarray(0, Math.min(content.length, 8e3));
  if (probe.includes(0)) {
    return content;
  }
  const out = Buffer.allocUnsafe(content.length);
  let w = 0;
  for (let i = 0; i < content.length; i += 1) {
    const b = content[i];
    if (b === 13) {
      const next = i + 1 < content.length ? content[i + 1] : -1;
      if (next === 10) {
        out[w++] = 10;
        i += 1;
      } else {
        out[w++] = 10;
      }
      continue;
    }
    out[w++] = b;
  }
  return out.subarray(0, w);
}
function caseCollidingEntries(repoRoot) {
  const backend = requireGitBackend();
  if (backend.hasRepo?.(repoRoot) !== true) {
    try {
      const fromIndex = readIndexPathBlobs(repoRoot);
      if (fromIndex) {
        return parseCaseCollisions(fromIndex);
      }
    } catch {
    }
  }
  const result = git(["ls-files", "-s"], { cwd: repoRoot });
  if (result.status !== 0) {
    return [];
  }
  const entries = [];
  for (const line of result.stdout.split("\n")) {
    if (!line) {
      continue;
    }
    const tab = line.indexOf("	");
    if (tab < 0) {
      continue;
    }
    const meta = line.slice(0, tab).split(/\s+/);
    const p = line.slice(tab + 1);
    const blob = meta[1] ?? "";
    entries.push({ path: p, blob });
  }
  return parseCaseCollisions(entries);
}
function dirtyCollisionVariant(repoRoot, collision) {
  let physicalHash = null;
  if (worktreeBlobHashIsRaw(repoRoot)) {
    try {
      const rel = collision.variants[0].path;
      const abs = path6.join(repoRoot, ...rel.split("/"));
      physicalHash = hashBlob(fs.readFileSync(abs));
    } catch {
      physicalHash = null;
    }
  }
  if (physicalHash === null) {
    const probe = git(["hash-object", "--", collision.variants[0].path], { cwd: repoRoot });
    if (probe.status !== 0) {
      return collision.variants[0].path;
    }
    physicalHash = probe.stdout.trim();
  }
  const dirty = collision.variants.find((v) => v.blob !== physicalHash);
  return (dirty ?? collision.variants[0]).path;
}
function worktreeBlobHashIsRaw(repoRoot) {
  const autocrlf = (bootstrapConfigEntry(repoRoot, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  if (autocrlf === "true" || autocrlf === "input") {
    return false;
  }
  const eol = (bootstrapConfigEntry(repoRoot, "core.eol")?.value ?? "").trim().toLowerCase();
  if (eol === "crlf") {
    return false;
  }
  return true;
}
function canProcessSimpleTextEolAttrs(cwd) {
  try {
    const gitDir = mainGitDir(cwd);
    return simpleTextEolAttrs(cwd, gitDir, "") !== "unsupported";
  } catch {
    return false;
  }
}
function canHashWorktreeInProcess(cwd) {
  if (worktreeBlobHashIsRaw(cwd) || canInProcessAutocrlfClean(cwd)) {
    return true;
  }
  const autocrlf = (bootstrapConfigEntry(cwd, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  if (autocrlf !== "true" && autocrlf !== "input") {
    return false;
  }
  return canProcessSimpleTextEolAttrs(cwd);
}
function hashWorktreeForCleanCompare(cwd, content, repoRelPath = "") {
  try {
    const gitDir = mainGitDir(cwd);
    const attr = simpleTextEolAttrs(cwd, gitDir, repoRelPath);
    if (attr === "unsupported") {
      return null;
    }
    if (attr === null) {
      if (worktreeBlobHashIsRaw(cwd)) {
        return hashBlob(content);
      }
      if (canInProcessAutocrlfClean(cwd)) {
        return hashBlob(autocrlfCleanBytes(content));
      }
      return null;
    }
    if (attr.text === false) {
      return hashBlob(content);
    }
    if (attr.text === true || attr.eol) {
      return hashBlob(autocrlfCleanBytes(content));
    }
    if (worktreeBlobHashIsRaw(cwd)) {
      return hashBlob(content);
    }
    const autocrlf = (bootstrapConfigEntry(cwd, "core.autocrlf")?.value ?? "").trim().toLowerCase();
    if (autocrlf === "true" || autocrlf === "input") {
      return hashBlob(autocrlfCleanBytes(content));
    }
    return hashBlob(content);
  } catch {
    return null;
  }
}
function autocrlfSmudgeBytes(content) {
  const probe = content.subarray(0, Math.min(content.length, 8e3));
  if (probe.includes(0)) {
    return content;
  }
  let extra = 0;
  for (let i = 0; i < content.length; i += 1) {
    if (content[i] === 10 && (i === 0 || content[i - 1] !== 13)) {
      extra += 1;
    }
  }
  if (extra === 0) {
    return content;
  }
  const out = Buffer.allocUnsafe(content.length + extra);
  let w = 0;
  for (let i = 0; i < content.length; i += 1) {
    const b = content[i];
    if (b === 10 && (i === 0 || content[i - 1] !== 13)) {
      out[w++] = 13;
      out[w++] = 10;
    } else {
      out[w++] = b;
    }
  }
  return out.subarray(0, w);
}
function worktreeDirtyVsIndexBlob(cwd, gitDir, abs, indexOid) {
  let work;
  try {
    work = fs.readFileSync(abs);
  } catch {
    return null;
  }
  const repoRel = path6.relative(cwd, abs).split(path6.sep).join("/");
  const attr = simpleTextEolAttrs(cwd, gitDir, repoRel);
  if (attr === "unsupported") {
    return null;
  }
  const obj = readLoose(gitDir, indexOid.toLowerCase());
  if (!obj || obj.type !== "blob") {
    return null;
  }
  const autocrlf = (bootstrapConfigEntry(cwd, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  let expected;
  if (attr === null) {
    if (worktreeBlobHashIsRaw(cwd)) {
      return hashBlob(work) !== indexOid.toLowerCase();
    }
    if (!canInProcessAutocrlfClean(cwd)) {
      return null;
    }
    expected = autocrlf === "true" ? autocrlfSmudgeBytes(obj.body) : obj.body;
  } else if (attr.text === false) {
    expected = obj.body;
  } else if (attr.eol === "crlf") {
    expected = autocrlfSmudgeBytes(obj.body);
  } else if (attr.eol === "lf") {
    expected = obj.body;
  } else if (attr.text === true) {
    expected = autocrlf === "true" ? autocrlfSmudgeBytes(obj.body) : obj.body;
  } else if (worktreeBlobHashIsRaw(cwd)) {
    return hashBlob(work) !== indexOid.toLowerCase();
  } else if (autocrlf === "true") {
    expected = autocrlfSmudgeBytes(obj.body);
  } else if (autocrlf === "input" || canInProcessAutocrlfClean(cwd)) {
    expected = obj.body;
  } else {
    return null;
  }
  return !work.equals(expected);
}
function statusPorcelainV1ZViaFs(cwd) {
  if (!canHashWorktreeInProcess(cwd)) {
    return null;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return null;
  }
  let headSha;
  try {
    headSha = readHeadDirect(cwd).sha;
  } catch {
    return null;
  }
  let gitDir;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return null;
  }
  let ignoreMatcher;
  try {
    ignoreMatcher = createGitIgnoreMatcher(cwd, gitDir);
  } catch {
    return null;
  }
  const headBlobs = headSha && CONCRETE_OBJECT_ID.test(headSha) ? listCommitBlobPaths(gitDir, headSha) : /* @__PURE__ */ new Map();
  if (headBlobs === null) {
    return null;
  }
  const indexEntries = readIndexPathBlobs(cwd);
  if (!indexEntries) {
    return null;
  }
  const indexMap = new Map(indexEntries.map((e) => [e.path, e.blob]));
  const parts = [];
  const tracked = /* @__PURE__ */ new Set([...indexMap.keys(), ...headBlobs.keys()]);
  for (const rel of [...tracked].sort()) {
    const abs = path6.join(cwd, ...rel.split("/"));
    const indexOid = indexMap.get(rel);
    const headOid = headBlobs.get(rel);
    let workExists = false;
    try {
      if (fs.existsSync(abs) && fs.statSync(abs).isFile()) {
        workExists = true;
      }
    } catch {
      return null;
    }
    let x = " ";
    let y = " ";
    if (indexOid === void 0) {
      if (headOid !== void 0) {
        x = "D";
      } else {
        continue;
      }
    } else if (headOid === void 0) {
      x = "A";
    } else if (indexOid !== headOid) {
      x = "M";
    }
    if (indexOid !== void 0) {
      if (!workExists) {
        y = "D";
      } else {
        const dirty = worktreeDirtyVsIndexBlob(cwd, gitDir, abs, indexOid);
        if (dirty === null) {
          return null;
        }
        if (dirty) {
          y = "M";
        }
      }
    }
    if (x !== " " || y !== " ") {
      parts.push(`${x}${y} ${rel}`);
    }
  }
  const untracked = [];
  const walk = (dirAbs, relPrefix) => {
    let ents;
    try {
      ents = fs.readdirSync(dirAbs, { withFileTypes: true });
    } catch {
      return false;
    }
    for (const ent of ents) {
      if (ent.name === ".git" || ent.name === ".sd") {
        continue;
      }
      const rel = relPrefix ? `${relPrefix}/${ent.name}` : ent.name;
      const child = path6.join(dirAbs, ent.name);
      if (ent.isDirectory()) {
        if (ignoreMatcher.isIgnored(rel, true)) {
          continue;
        }
        if (!walk(child, rel)) {
          return false;
        }
      } else if (ent.isFile()) {
        if (!indexMap.has(rel) && !ignoreMatcher.isIgnored(rel, false)) {
          untracked.push(rel);
        }
      }
    }
    return true;
  };
  if (!walk(cwd, "")) {
    return null;
  }
  untracked.sort();
  for (const rel of untracked) {
    parts.push(`?? ${rel}`);
  }
  return { status: 0, stdout: parts.length > 0 ? `${parts.join("\0")}\0` : "", stderr: "" };
}
function statusBranchV2ZViaFs(cwd) {
  if (!canHashWorktreeInProcess(cwd)) {
    return null;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return null;
  }
  let head;
  try {
    head = readHeadDirect(cwd);
  } catch {
    return null;
  }
  let gitDir;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return null;
  }
  let ignoreMatcher;
  try {
    ignoreMatcher = createGitIgnoreMatcher(cwd, gitDir);
  } catch {
    return null;
  }
  const headMeta = head.sha && CONCRETE_OBJECT_ID.test(head.sha) ? listCommitBlobMeta(gitDir, head.sha) : /* @__PURE__ */ new Map();
  if (headMeta === null) {
    return null;
  }
  const indexEntries = readIndexPathBlobs(cwd);
  if (!indexEntries) {
    return null;
  }
  const indexMap = new Map(indexEntries.map((e) => [e.path, e]));
  const parts = [];
  const oid = head.sha && CONCRETE_OBJECT_ID.test(head.sha) ? head.sha : "(unknown)";
  parts.push(`# branch.oid ${oid}`);
  if (head.ref) {
    const short = head.ref.startsWith("refs/heads/") ? head.ref.slice("refs/heads/".length) : head.ref;
    parts.push(`# branch.head ${short}`);
  } else {
    parts.push("# branch.head (detached)");
  }
  const tracked = /* @__PURE__ */ new Set([...indexMap.keys(), ...headMeta.keys()]);
  for (const rel of [...tracked].sort()) {
    const indexEnt = indexMap.get(rel);
    const headEnt = headMeta.get(rel);
    const abs = path6.join(cwd, ...rel.split("/"));
    let workMode = "100644";
    let workExists = false;
    try {
      if (fs.existsSync(abs) && fs.statSync(abs).isFile()) {
        workExists = true;
        const st = fs.statSync(abs);
        workMode = (st.mode & 73) !== 0 ? "100755" : "100644";
      }
    } catch {
      return null;
    }
    let x = ".";
    let y = ".";
    if (indexEnt === void 0) {
      if (headEnt !== void 0) {
        x = "D";
      } else {
        continue;
      }
    } else if (headEnt === void 0) {
      x = "A";
    } else if (indexEnt.blob !== headEnt.oid) {
      x = "M";
    }
    if (indexEnt !== void 0) {
      if (!workExists) {
        y = "D";
      } else {
        const dirty = worktreeDirtyVsIndexBlob(cwd, gitDir, abs, indexEnt.blob);
        if (dirty === null) {
          return null;
        }
        if (dirty) {
          y = "M";
        }
      }
    }
    if (x === "." && y === ".") {
      continue;
    }
    const mH = headEnt?.mode ?? indexEnt?.mode ?? "100644";
    const mI = indexEnt?.mode ?? headEnt?.mode ?? "100644";
    const mW = workExists ? workMode : "000000";
    const hH = headEnt?.oid ?? "0".repeat((indexEnt?.blob ?? headEnt?.oid ?? "0".repeat(40)).length);
    const hI = indexEnt?.blob ?? "0".repeat(hH.length);
    parts.push(`1 ${x}${y} N... ${mH} ${mI} ${mW} ${hH} ${hI} ${rel}`);
  }
  const untracked = [];
  const walk = (dirAbs, relPrefix) => {
    let ents;
    try {
      ents = fs.readdirSync(dirAbs, { withFileTypes: true });
    } catch {
      return false;
    }
    for (const ent of ents) {
      if (ent.name === ".git" || ent.name === ".sd") {
        continue;
      }
      const rel = relPrefix ? `${relPrefix}/${ent.name}` : ent.name;
      const child = path6.join(dirAbs, ent.name);
      if (ent.isDirectory()) {
        if (ignoreMatcher.isIgnored(rel, true)) {
          continue;
        }
        if (!walk(child, rel)) {
          return false;
        }
      } else if (ent.isFile()) {
        if (!indexMap.has(rel) && !ignoreMatcher.isIgnored(rel, false)) {
          untracked.push(rel);
        }
      }
    }
    return true;
  };
  if (!walk(cwd, "")) {
    return null;
  }
  untracked.sort();
  for (const rel of untracked) {
    parts.push(`? ${rel}`);
  }
  return { status: 0, stdout: parts.length > 0 ? `${parts.join("\0")}\0` : "", stderr: "" };
}
function treeDroppingIndexEntry(repoRoot, fromRef, dropPath) {
  const scratchIndex = path6.join(repoRoot, ".git", `sd-collision-${process.pid}-${Date.now()}.index`);
  return buildTree2(repoRoot, fromRef, [{ path: dropPath, entry: null }], scratchIndex);
}
function resetIndexToRef(repoRoot, ref) {
  const ls = lsTreeRecursiveZViaLoose(ref, repoRoot);
  if (ls && ls.status === 0) {
    const entries = [];
    let ok = true;
    for (const rec of ls.stdout.split("\0")) {
      if (!rec) {
        continue;
      }
      const tab = rec.indexOf("	");
      if (tab < 0) {
        ok = false;
        break;
      }
      const meta = rec.slice(0, tab);
      const rel = rec.slice(tab + 1);
      const m = meta.match(/^(\d+) (\w+) ([0-9a-f]{40})$/i);
      if (!m || !rel) {
        ok = false;
        break;
      }
      const kind = m[2];
      if (kind !== "blob" && kind !== "commit") {
        continue;
      }
      entries.push({ mode: Number.parseInt(m[1], 8), oidHex: m[3].toLowerCase(), path: rel });
    }
    if (ok) {
      const written = writeFullIndexViaFs(repoRoot, entries);
      if (written && written.status === 0) {
        return;
      }
    }
  }
  const rt = git(["read-tree", ref], { cwd: repoRoot });
  if (rt.status !== 0) {
    throw new Error(`git read-tree ${ref} (live index) failed: ${rt.stderr.trim()}`);
  }
  git(["update-index", "-q", "--refresh"], { cwd: repoRoot });
}
function modifiedAgainstHead(cwd) {
  const viaFs = modifiedAgainstHeadViaFs(cwd);
  if (viaFs !== null) {
    return viaFs;
  }
  const r = git(["diff", "--no-renames", "--name-only", "-z", "HEAD"], { cwd });
  if (r.status !== 0) {
    return null;
  }
  const out = /* @__PURE__ */ new Set();
  for (const rel of r.stdout.split("\0")) {
    if (rel) {
      out.add(rel);
    }
  }
  return out;
}
function modifiedAgainstHeadViaFs(cwd) {
  if (!canHashWorktreeInProcess(cwd)) {
    return null;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return null;
  }
  let headSha;
  try {
    headSha = readHeadDirect(cwd).sha;
  } catch {
    return null;
  }
  if (!headSha || !CONCRETE_OBJECT_ID.test(headSha)) {
    return null;
  }
  let gitDir;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return null;
  }
  const headBlobs = listCommitBlobPaths(gitDir, headSha);
  if (!headBlobs) {
    return null;
  }
  const indexEntries = readIndexPathBlobs(cwd);
  if (!indexEntries) {
    return null;
  }
  const paths = /* @__PURE__ */ new Set([...headBlobs.keys(), ...indexEntries.map((e) => e.path)]);
  const out = /* @__PURE__ */ new Set();
  for (const rel of paths) {
    const abs = path6.join(cwd, ...rel.split("/"));
    let workOid = null;
    try {
      if (fs.existsSync(abs) && fs.statSync(abs).isFile()) {
        workOid = hashWorktreeForCleanCompare(cwd, fs.readFileSync(abs), rel);
        if (workOid === null) {
          out.add(rel);
          continue;
        }
      }
    } catch {
      out.add(rel);
      continue;
    }
    const headOid = headBlobs.get(rel) ?? null;
    if (workOid !== headOid) {
      out.add(rel);
    }
  }
  return out;
}
function listCommitBlobPaths(gitDir, commitSha) {
  const meta = listCommitBlobMeta(gitDir, commitSha);
  if (!meta) {
    return null;
  }
  const out = /* @__PURE__ */ new Map();
  for (const [p, v] of meta) {
    out.set(p, v.oid);
  }
  return out;
}
function listCommitBlobMeta(gitDir, commitSha) {
  const commit = readLoose(gitDir, commitSha.toLowerCase());
  if (!commit || commit.type !== "commit") {
    return null;
  }
  const treeMatch = commit.body.toString("utf8").match(/^tree ([0-9a-f]{40,64})/m);
  if (!treeMatch) {
    return null;
  }
  const out = /* @__PURE__ */ new Map();
  if (!walkTreeBlobs(gitDir, treeMatch[1], "", out)) {
    return null;
  }
  return out;
}
function walkTreeBlobs(gitDir, treeOid, prefix, out) {
  const tree = readLoose(gitDir, treeOid.toLowerCase());
  if (!tree || tree.type !== "tree") {
    return false;
  }
  const oidByteLen = treeOid.length / 2;
  if (oidByteLen !== 20 && oidByteLen !== 32) {
    return false;
  }
  let offset = 0;
  const body = tree.body;
  while (offset < body.length) {
    const sp = body.indexOf(32, offset);
    if (sp < 0) {
      return false;
    }
    const modeRaw = body.toString("utf8", offset, sp);
    const mode = modeRaw.length >= 6 ? modeRaw.slice(-6) : modeRaw.padStart(6, "0");
    const nul = body.indexOf(0, sp + 1);
    if (nul < 0 || nul + 1 + oidByteLen > body.length) {
      return false;
    }
    const name = body.toString("utf8", sp + 1, nul);
    const hash = body.subarray(nul + 1, nul + 1 + oidByteLen).toString("hex");
    offset = nul + 1 + oidByteLen;
    const rel = prefix ? `${prefix}/${name}` : name;
    if (modeRaw === "40000" || modeRaw === "040000" || mode === "040000") {
      if (!walkTreeBlobs(gitDir, hash, rel, out)) {
        return false;
      }
    } else if (modeRaw.startsWith("100") || mode.startsWith("100")) {
      out.set(rel, { oid: hash, mode: mode.startsWith("100") ? mode : modeRaw.padStart(6, "0") });
    } else if (modeRaw === "120000" || modeRaw === "160000" || mode === "120000" || mode === "160000") {
      out.set(rel, { oid: hash, mode: modeRaw.length >= 6 ? modeRaw.slice(-6) : modeRaw.padStart(6, "0") });
    }
  }
  return true;
}
function diffCachedNamesZViaFs(cwd) {
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  try {
    const headSha = readHeadDirect(cwd).sha;
    if (!headSha || !CONCRETE_OBJECT_ID.test(headSha)) {
      return null;
    }
    const headBlobs = listCommitBlobPaths(mainGitDir(cwd), headSha);
    if (!headBlobs) {
      return null;
    }
    const indexEntries = readIndexPathBlobs(cwd);
    if (!indexEntries) {
      return null;
    }
    const indexMap = new Map(indexEntries.map((e) => [e.path, e.blob]));
    const names = [];
    const paths = /* @__PURE__ */ new Set([...indexMap.keys(), ...headBlobs.keys()]);
    for (const p of [...paths].sort()) {
      const i = indexMap.get(p);
      const h = headBlobs.get(p);
      if (i === h) {
        continue;
      }
      names.push(p);
    }
    return { status: 0, stdout: names.length > 0 ? `${names.join("\0")}\0` : "", stderr: "" };
  } catch {
    return null;
  }
}
function diffNameStatusZBetweenViaFs(left, right, cwd) {
  if (!CONCRETE_OBJECT_ID.test(left) || !CONCRETE_OBJECT_ID.test(right)) {
    return null;
  }
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  try {
    const gitDir = mainGitDir(cwd);
    const a = listCommitBlobPaths(gitDir, left);
    const b = listCommitBlobPaths(gitDir, right);
    if (!a || !b) {
      return null;
    }
    const paths = /* @__PURE__ */ new Set([...a.keys(), ...b.keys()]);
    const parts = [];
    for (const p of [...paths].sort()) {
      const leftOid = a.get(p);
      const rightOid = b.get(p);
      if (leftOid === rightOid) {
        continue;
      }
      if (leftOid === void 0) {
        parts.push("A", p);
      } else if (rightOid === void 0) {
        parts.push("D", p);
      } else {
        parts.push("M", p);
      }
    }
    return { status: 0, stdout: parts.length > 0 ? `${parts.join("\0")}\0` : "", stderr: "" };
  } catch {
    return null;
  }
}
function phantomEditPaths(cwd, editRels) {
  const phantoms = /* @__PURE__ */ new Set();
  if (editRels.length === 0) {
    return phantoms;
  }
  const realEdits = modifiedAgainstHead(cwd);
  if (realEdits === null) {
    return phantoms;
  }
  for (const rel of editRels) {
    if (!realEdits.has(rel)) {
      phantoms.add(rel);
    }
  }
  return phantoms;
}
function phantomEditPathsFromStatus(cwd, edits) {
  if (edits.length === 0) {
    return /* @__PURE__ */ new Set();
  }
  const regularModes = /* @__PURE__ */ new Set(["100644", "100755"]);
  const candidates = [];
  for (const edit of edits) {
    const worktreeChanged = edit.xy.length >= 2 && edit.xy[1] !== "." && edit.xy[1] !== " ";
    const safeIndexHead = edit.mH !== void 0 && edit.mI !== void 0 && edit.hH !== void 0 && edit.hI !== void 0 && edit.mH === edit.mI && edit.hH === edit.hI && /^[0-9a-f]{40}(?:[0-9a-f]{24})?$/.test(edit.hH);
    const supportedModes = regularModes.has(edit.mH ?? "") && regularModes.has(edit.mI ?? "") && regularModes.has(edit.mW ?? "");
    if (!worktreeChanged || !safeIndexHead || !supportedModes) {
      return phantomEditPaths(cwd, edits.map(({ path: path18 }) => path18));
    }
    candidates.push(edit);
  }
  let worktreeOids;
  try {
    worktreeOids = hashObjectNoWriteBatch(candidates.map(({ path: path18 }) => path18), cwd);
  } catch {
    return phantomEditPaths(cwd, edits.map(({ path: path18 }) => path18));
  }
  const phantoms = /* @__PURE__ */ new Set();
  for (let i = 0; i < candidates.length; i += 1) {
    const edit = candidates[i];
    if (worktreeOids[i] === edit.hH && edit.mW === edit.mH) {
      phantoms.add(edit.path);
    }
  }
  return phantoms;
}
function filterAffectedPaths(repoRoot, repoRelPaths) {
  const affected = /* @__PURE__ */ new Set();
  const paths = [...new Set(repoRelPaths)].filter((p) => p.length > 0 && !p.includes("\0"));
  if (paths.length === 0) {
    return affected;
  }
  const autocrlf = (bootstrapConfigEntry(repoRoot, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  const eolConfig = (bootstrapConfigEntry(repoRoot, "core.eol")?.value ?? "").trim().toLowerCase();
  const conversionConfigured = autocrlf === "true" || autocrlf === "input" || eolConfig !== "" && eolConfig !== "native";
  if (!conversionConfigured) {
    let gitDir = null;
    try {
      gitDir = mainGitDir(repoRoot);
    } catch {
      gitDir = null;
    }
    const attrFiles = [
      path6.join(repoRoot, ".gitattributes"),
      ...gitDir ? [path6.join(gitDir, "info", "attributes")] : []
    ];
    if (attrFiles.every((f) => !fs.existsSync(f))) {
      return affected;
    }
  }
  const attrs = ["filter", "ident", "text", "eol"];
  const r = gitBuf(["check-attr", "--stdin", "-z", ...attrs], {
    cwd: repoRoot,
    stdin: Buffer.from(paths.join("\0"), "utf8")
  });
  if (r.status !== 0) {
    for (const p of paths) {
      affected.add(p);
    }
    return affected;
  }
  const fields = r.stdout.toString("utf8").split("\0");
  const seen = /* @__PURE__ */ new Map();
  for (let i = 0; i + 2 < fields.length; i += 3) {
    const [p, attr, value] = [fields[i], fields[i + 1], fields[i + 2]];
    if (p.length === 0) {
      continue;
    }
    const row = seen.get(p) ?? /* @__PURE__ */ new Map();
    row.set(attr, value);
    seen.set(p, row);
  }
  for (const p of paths) {
    const row = seen.get(p);
    const text = row?.get("text");
    if (text === "unset") {
      continue;
    }
    const specified = (name) => {
      const v = row?.get(name);
      return v !== void 0 && v !== "unspecified" && v !== "unset";
    };
    if (specified("filter") || specified("ident") || specified("eol") || specified("text") || conversionConfigured) {
      affected.add(p);
    }
  }
  return affected;
}
function catBlob(sha, cwd) {
  if (CONCRETE_OBJECT_ID.test(sha)) {
    try {
      const obj = readLoose(mainGitDir(cwd), sha.toLowerCase());
      if (obj?.type === "blob") {
        return obj.body;
      }
    } catch {
    }
  }
  const r = gitBuf(["cat-file", "blob", sha], { cwd });
  if (r.status !== 0) {
    throw new Error(`git cat-file failed for ${sha}: ${r.stderr}`);
  }
  return r.stdout;
}
function validateBlobObjectsBatch(objectIds, cwd) {
  const result = /* @__PURE__ */ new Map();
  const unique = [];
  const seen = /* @__PURE__ */ new Set();
  for (const objectId of objectIds) {
    if (!/^[0-9a-f]{40}$/.test(objectId) && !/^[0-9a-f]{64}$/.test(objectId)) {
      result.set(objectId, { status: "invalid-id" });
      continue;
    }
    if (!seen.has(objectId)) {
      seen.add(objectId);
      unique.push(objectId);
    }
  }
  if (unique.length === 0) {
    return result;
  }
  const checked = git(["cat-file", "--batch-check"], { cwd, stdin: `${unique.join("\n")}
` });
  if (checked.status !== 0) {
    for (const objectId of unique) {
      result.set(objectId, { status: "unreadable" });
    }
    return result;
  }
  const lines = checked.stdout.split(/\r?\n/);
  for (let i = 0; i < unique.length; i += 1) {
    const objectId = unique[i];
    const line = lines[i] ?? "";
    if (line === `${objectId} missing`) {
      result.set(objectId, { status: "missing" });
      continue;
    }
    const match = line.match(/^[0-9a-f]{40,64} (\S+) \d+$/);
    if (!match) {
      result.set(objectId, { status: "unreadable" });
      continue;
    }
    const type = match[1];
    result.set(objectId, type === "blob" ? { status: "blob" } : { status: "non-blob", type });
  }
  return result;
}
function blobSize(sha, cwd) {
  if (CONCRETE_OBJECT_ID.test(sha)) {
    try {
      const obj = readLoose(mainGitDir(cwd), sha.toLowerCase());
      if (obj?.type === "blob") {
        return obj.body.length;
      }
    } catch {
    }
  }
  const r = git(["cat-file", "-s", sha], { cwd });
  if (r.status !== 0) {
    throw new Error(`git cat-file -s failed for ${sha}: ${r.stderr}`);
  }
  const size = Number.parseInt(r.stdout.trim(), 10);
  if (!Number.isFinite(size) || size < 0) {
    throw new Error(`git cat-file -s returned a non-size for ${sha}: ${r.stdout.trim()}`);
  }
  return size;
}
function catFileFiltered(sha, repoRelPath, cwd) {
  assertRepoRelativePath(repoRelPath);
  const viaFs = catFileFilteredViaFs(sha, repoRelPath, cwd);
  if (viaFs !== null) {
    return viaFs;
  }
  const r = gitBuf(["cat-file", "--filters", `--path=${repoRelPath}`, sha], { cwd });
  if (r.status !== 0) {
    throw new Error(`git cat-file --filters failed for ${repoRelPath}@${sha}: ${r.stderr}`);
  }
  return r.stdout;
}
function catFileFilteredViaFs(sha, repoRelPath, cwd) {
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  let gitDir;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return null;
  }
  const attrEol = simpleTextEolAttrs(cwd, gitDir, repoRelPath);
  if (attrEol === "unsupported") {
    return null;
  }
  if (attrEol === null) {
    if (!canInProcessAutocrlfClean(cwd)) {
      return null;
    }
  }
  const obj = readLoose(gitDir, sha.toLowerCase());
  if (!obj || obj.type !== "blob") {
    return null;
  }
  if (attrEol) {
    if (attrEol.text === false) {
      return obj.body;
    }
    if (attrEol.eol === "crlf") {
      return autocrlfSmudgeBytes(obj.body);
    }
    if (attrEol.eol === "lf") {
      return obj.body;
    }
  }
  const autocrlf = (bootstrapConfigEntry(cwd, "core.autocrlf")?.value ?? "").trim().toLowerCase();
  if (autocrlf === "true") {
    return autocrlfSmudgeBytes(obj.body);
  }
  if (autocrlf === "input") {
    return obj.body;
  }
  if (attrEol?.text) {
    return obj.body;
  }
  return null;
}
function simpleTextEolAttrs(cwd, gitDir, repoRelPath) {
  const files = [path6.join(cwd, ".gitattributes"), path6.join(gitDir, "info", "attributes")];
  const existing = files.filter((f) => fs.existsSync(f));
  if (existing.length === 0) {
    return null;
  }
  let text;
  let eol;
  for (const file of existing) {
    let raw;
    try {
      raw = fs.readFileSync(file, "utf8");
    } catch {
      return "unsupported";
    }
    for (const lineRaw of raw.split(/\r?\n/)) {
      const line = lineRaw.replace(/#.*$/, "").trim();
      if (!line) {
        continue;
      }
      const parts = line.split(/\s+/);
      const pattern = parts[0];
      let lineText;
      let lineEol;
      let byteAffecting = false;
      for (let i = 1; i < parts.length; i += 1) {
        const a = parts[i];
        if (a === "diff" || a === "-diff" || a.startsWith("diff=") || a === "merge" || a === "-merge" || a.startsWith("merge=")) {
          continue;
        }
        if (a.startsWith("filter") || a === "ident" || a === "-ident") {
          return "unsupported";
        }
        if (a === "text" || a === "text=auto") {
          byteAffecting = true;
          lineText = true;
        } else if (a === "-text") {
          byteAffecting = true;
          lineText = false;
        } else if (a.startsWith("eol=")) {
          byteAffecting = true;
          lineEol = a.slice(4).toLowerCase();
          if (lineEol !== "crlf" && lineEol !== "lf" && lineEol !== "native") {
            return "unsupported";
          }
        } else if (a === "binary") {
          byteAffecting = true;
          lineText = false;
        } else {
          return "unsupported";
        }
      }
      if (!byteAffecting) {
        continue;
      }
      if (pattern !== "*" && pattern !== repoRelPath) {
        if (/[*?[\]\\]/.test(pattern) || pattern.startsWith(":") || pattern.includes("/")) {
          return "unsupported";
        }
        continue;
      }
      if (lineText !== void 0) {
        text = lineText;
      }
      if (lineEol !== void 0) {
        eol = lineEol;
      }
    }
  }
  return { text, eol };
}
async function catFileFilteredAsync(sha, repoRelPath, cwd) {
  assertRepoRelativePath(repoRelPath);
  const viaFs = catFileFilteredViaFs(sha, repoRelPath, cwd);
  if (viaFs !== null) {
    return viaFs;
  }
  const r = await gitBufAsync(["cat-file", "--filters", `--path=${repoRelPath}`, sha], { cwd });
  if (r.status !== 0) {
    throw new Error(`git cat-file --filters failed for ${repoRelPath}@${sha}: ${r.stderr}`);
  }
  return r.stdout;
}
function revParse(rev, cwd) {
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) !== true) {
    if (rev === "HEAD") {
      try {
        const { sha } = readHeadDirect(cwd);
        if (sha) {
          return sha;
        }
      } catch {
      }
    } else if (rev === "FETCH_HEAD") {
      try {
        const sha = readFetchHeadSha(cwd);
        if (sha) {
          return sha;
        }
      } catch {
      }
    } else if (rev.startsWith("refs/")) {
      try {
        const sha = resolveRefViaFs(cwd, rev);
        if (sha) {
          return sha;
        }
      } catch {
      }
    }
  }
  const r = git(["rev-parse", rev], { cwd });
  if (r.status !== 0) {
    return null;
  }
  return r.stdout.trim();
}
function readFetchHeadSha(cwd) {
  const file = path6.join(mainGitDir(cwd), "FETCH_HEAD");
  if (!fs.existsSync(file)) {
    return null;
  }
  const first = fs.readFileSync(file, "utf8").split(/\r?\n/, 1)[0] ?? "";
  const sha = first.split(/\s/, 1)[0] ?? "";
  return CONCRETE_OBJECT_ID.test(sha) ? sha : null;
}
function resolveCommit(rev, cwd) {
  if (rev === "HEAD" || rev === "FETCH_HEAD" || rev.startsWith("refs/heads/") || rev.startsWith("refs/remotes/") || rev.startsWith("refs/sd/")) {
    return revParse(rev, cwd);
  }
  if (CONCRETE_OBJECT_ID.test(rev) && requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const obj = readLoose(mainGitDir(cwd), rev.toLowerCase());
      if (obj?.type === "commit") {
        return rev.toLowerCase();
      }
      if (obj) {
        return null;
      }
    } catch {
    }
  }
  const r = git(["rev-parse", "--verify", "--quiet", `${rev}^{commit}`], { cwd });
  if (r.status !== 0) {
    return null;
  }
  const sha = r.stdout.trim();
  return sha || null;
}
function lookupBlobAt(ref, repoRelPath, cwd) {
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const sha = CONCRETE_OBJECT_ID.test(ref) ? ref.toLowerCase() : revParse(ref, cwd);
      if (sha && CONCRETE_OBJECT_ID.test(sha)) {
        const blobs = listCommitBlobPaths(mainGitDir(cwd), sha);
        if (blobs) {
          return blobs.get(repoRelPath) ?? null;
        }
      }
    } catch {
    }
  }
  const r = git(["ls-tree", "-r", ref, "--", repoRelPath], { cwd });
  if (r.status !== 0) {
    return null;
  }
  const line = r.stdout.trim().split("\n")[0];
  if (!line) {
    return null;
  }
  const m = line.match(/^\d+\s+blob\s+([0-9a-f]{40,64})\s+/);
  return m ? m[1] : null;
}
var blobLookupMemo = /* @__PURE__ */ new Map();
var CONCRETE_OBJECT_ID = /^[0-9a-f]{40,64}$/;
function lookupBlobsAtBatch(ref, paths, cwd) {
  const out = /* @__PURE__ */ new Map();
  if (paths.length === 0) {
    return out;
  }
  let concreteRef = ref;
  if (!CONCRETE_OBJECT_ID.test(ref) && requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const peeled = revParse(ref, cwd);
      if (peeled && CONCRETE_OBJECT_ID.test(peeled)) {
        concreteRef = peeled.toLowerCase();
      }
    } catch {
    }
  }
  const memo = CONCRETE_OBJECT_ID.test(concreteRef) ? getBlobMemo(cwd, concreteRef) : void 0;
  const unique = [];
  const seen = /* @__PURE__ */ new Set();
  for (const p of paths) {
    if (p.includes("\n") || p.includes("\r")) {
      continue;
    }
    if (seen.has(p)) {
      continue;
    }
    seen.add(p);
    const remembered = memo?.get(p);
    if (remembered !== void 0) {
      out.set(p, remembered);
      continue;
    }
    unique.push(p);
  }
  if (unique.length === 0) {
    return out;
  }
  if (CONCRETE_OBJECT_ID.test(concreteRef) && requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const blobs = listCommitBlobPaths(mainGitDir(cwd), concreteRef);
      if (blobs) {
        for (const p of unique) {
          const oid = blobs.has(p) ? blobs.get(p) : null;
          out.set(p, oid);
          memo?.set(p, oid);
        }
        return out;
      }
    } catch {
    }
  }
  const stdin = unique.map((p) => `${ref}:${p}`).join("\n") + "\n";
  const r = git(["cat-file", "--batch-check"], { cwd, stdin });
  if (r.status !== 0) {
    for (const p of unique) {
      out.set(p, null);
    }
    return out;
  }
  const lines = r.stdout.split("\n");
  for (let i = 0; i < unique.length; i += 1) {
    const line = lines[i] ?? "";
    const m = line.match(/^([0-9a-f]{40,64}) blob\b/);
    const oid = m ? m[1] : null;
    out.set(unique[i], oid);
    memo?.set(unique[i], oid);
  }
  return out;
}
function getBlobMemo(cwd, ref) {
  const key2 = `${cwd}\0${ref}`;
  const existing = blobLookupMemo.get(key2);
  if (existing) {
    return existing;
  }
  const created = /* @__PURE__ */ new Map();
  blobLookupMemo.set(key2, created);
  return created;
}
var LS_TREE_ARGV_BUDGET_BYTES = 3e4;
function chunkPathspecsByArgvBudget(paths, budgetBytes) {
  const chunks = [];
  let current = [];
  let currentBytes = 0;
  for (const p of paths) {
    const cost = Buffer.byteLength(p, "utf8") + 1;
    if (current.length > 0 && currentBytes + cost > budgetBytes) {
      chunks.push(current);
      current = [];
      currentBytes = 0;
    }
    current.push(p);
    currentBytes += cost;
  }
  if (current.length > 0) {
    chunks.push(current);
  }
  return chunks;
}
function lsTreeInfoZBatched(ref, paths, cwd, budgetBytes = LS_TREE_ARGV_BUDGET_BYTES) {
  if (paths.length > 0 && requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const sha = CONCRETE_OBJECT_ID.test(ref) ? ref.toLowerCase() : revParse(ref, cwd);
      if (sha && CONCRETE_OBJECT_ID.test(sha)) {
        const meta = listCommitBlobMeta(mainGitDir(cwd), sha);
        if (meta) {
          const parts = [];
          for (const p of paths) {
            const ent = meta.get(p);
            if (!ent) {
              continue;
            }
            parts.push(`${ent.mode} blob ${ent.oid}	${p}`);
          }
          return { status: 0, stdout: parts.length > 0 ? `${parts.join("\0")}\0` : "", stderr: "" };
        }
      }
    } catch {
    }
  }
  let combined = "";
  for (const chunk of chunkPathspecsByArgvBudget(paths, budgetBytes)) {
    const r = git(["ls-tree", "-r", "-z", ref, "--", ...chunk], { cwd });
    if (r.status !== 0) {
      return r;
    }
    combined += r.stdout;
  }
  return { status: 0, stdout: combined, stderr: "" };
}
var READ_BLOBS_BATCH_BUDGET_BYTES = 256 * 1024 * 1024;
async function readBlobsAtBatch(ref, paths, cwd, maxBatchBytes = READ_BLOBS_BATCH_BUDGET_BYTES) {
  const out = /* @__PURE__ */ new Map();
  if (paths.length === 0) {
    return out;
  }
  for (const p of paths) {
    out.set(p, null);
  }
  const unique = [];
  const seen = /* @__PURE__ */ new Set();
  for (const p of paths) {
    if (p.includes("\n") || p.includes("\r")) {
      continue;
    }
    if (seen.has(p)) {
      continue;
    }
    seen.add(p);
    unique.push(p);
  }
  if (unique.length === 0) {
    return out;
  }
  const lsTree2 = lsTreeInfoZBatched(ref, unique, cwd);
  if (lsTree2.status !== 0) {
    return out;
  }
  const pathToOid = /* @__PURE__ */ new Map();
  const entries = lsTree2.stdout.split("\0");
  for (const entry of entries) {
    if (!entry) {
      continue;
    }
    const tab = entry.indexOf("	");
    if (tab < 0) {
      continue;
    }
    const meta = entry.slice(0, tab);
    const repoRel = entry.slice(tab + 1);
    const m = meta.match(/^\d+\s+blob\s+([0-9a-f]{40,64})$/);
    if (!m) {
      continue;
    }
    pathToOid.set(repoRel, m[1]);
  }
  const oids = [];
  for (const p of unique) {
    const oid = pathToOid.get(p);
    if (!oid) {
      continue;
    }
    oids.push({ oid, path: p });
  }
  if (oids.length === 0) {
    return out;
  }
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const gitDir = mainGitDir(cwd);
      let allLoose = true;
      for (const { oid, path: repoRel } of oids) {
        const obj = readLoose(gitDir, oid.toLowerCase());
        if (!obj || obj.type !== "blob") {
          allLoose = false;
          break;
        }
        out.set(repoRel, obj.body);
      }
      if (allLoose) {
        return out;
      }
      for (const p of unique) {
        out.set(p, null);
      }
    } catch {
      for (const p of unique) {
        out.set(p, null);
      }
    }
  }
  const uniqueOids = [...new Set(oids.map((entry) => entry.oid))];
  const sizeByOid = await blobSizesForOids(uniqueOids, cwd);
  const groups = chunkBlobReadsBySizeBudget(oids, (entry) => sizeByOid.get(entry.oid) ?? 0, maxBatchBytes);
  for (const group of groups) {
    const batch = await gitBufAsync(["cat-file", "--batch"], { cwd, stdin: `${group.map(({ oid }) => oid).join("\n")}
` });
    if (batch.status !== 0) {
      return out;
    }
    parseCatFileBatchInto(batch.stdout ?? Buffer.alloc(0), group, out);
  }
  return out;
}
async function blobSizesForOids(oids, cwd) {
  const sizes = /* @__PURE__ */ new Map();
  if (oids.length === 0) {
    return sizes;
  }
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const gitDir = mainGitDir(cwd);
      let allLoose = true;
      for (const oid of oids) {
        if (!CONCRETE_OBJECT_ID.test(oid)) {
          allLoose = false;
          break;
        }
        const obj = readLoose(gitDir, oid.toLowerCase());
        if (!obj || obj.type !== "blob") {
          allLoose = false;
          break;
        }
        sizes.set(oid, obj.body.length);
      }
      if (allLoose) {
        return sizes;
      }
      sizes.clear();
    } catch {
      sizes.clear();
    }
  }
  const r = await gitAsync(["cat-file", "--batch-check"], { cwd, stdin: `${oids.join("\n")}
` });
  if (r.status !== 0) {
    return sizes;
  }
  for (const line of r.stdout.split("\n")) {
    const m = line.match(/^([0-9a-f]{40,64}) blob (\d+)$/);
    if (m) {
      sizes.set(m[1], Number.parseInt(m[2], 10));
    }
  }
  return sizes;
}
function chunkBlobReadsBySizeBudget(entries, sizeOf, budgetBytes) {
  const chunks = [];
  let current = [];
  let currentBytes = 0;
  for (const entry of entries) {
    const size = sizeOf(entry);
    if (current.length > 0 && currentBytes + size > budgetBytes) {
      chunks.push(current);
      current = [];
      currentBytes = 0;
    }
    current.push(entry);
    currentBytes += size;
  }
  if (current.length > 0) {
    chunks.push(current);
  }
  return chunks;
}
function parseCatFileBatchInto(stdout, entries, out) {
  let offset = 0;
  for (const { path: path18 } of entries) {
    const headerEnd = stdout.indexOf(10, offset);
    if (headerEnd < 0) {
      out.set(path18, null);
      break;
    }
    const header = stdout.subarray(offset, headerEnd).toString("utf8");
    offset = headerEnd + 1;
    const missingMatch = header.match(/^([0-9a-f]{40,64}) missing$/);
    if (missingMatch) {
      out.set(path18, null);
      continue;
    }
    const blobMatch = header.match(/^([0-9a-f]{40,64}) (\S+) (\d+)$/);
    if (!blobMatch) {
      out.set(path18, null);
      continue;
    }
    const [, , type, sizeText] = blobMatch;
    const size = Number.parseInt(sizeText, 10);
    const contentStart = offset;
    const contentEnd = contentStart + size;
    if (contentEnd + 1 > stdout.length) {
      out.set(path18, null);
      break;
    }
    if (type === "blob") {
      out.set(path18, stdout.subarray(contentStart, contentEnd));
    } else {
      out.set(path18, null);
    }
    offset = contentEnd + 1;
  }
}
async function catBlobsBatch(shas, cwd) {
  const out = /* @__PURE__ */ new Map();
  if (shas.length === 0) {
    return out;
  }
  const unique = [];
  const seen = /* @__PURE__ */ new Set();
  for (const sha of shas) {
    if (seen.has(sha)) {
      continue;
    }
    seen.add(sha);
    unique.push(sha);
    out.set(sha, null);
  }
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const gitDir = mainGitDir(cwd);
      let allLoose = true;
      for (const sha of unique) {
        if (!CONCRETE_OBJECT_ID.test(sha)) {
          allLoose = false;
          break;
        }
        const obj = readLoose(gitDir, sha.toLowerCase());
        if (!obj || obj.type !== "blob") {
          allLoose = false;
          break;
        }
        out.set(sha, obj.body);
      }
      if (allLoose) {
        return out;
      }
      for (const sha of unique) {
        out.set(sha, null);
      }
    } catch {
      for (const sha of unique) {
        out.set(sha, null);
      }
    }
  }
  const entries = unique.map((sha) => ({ oid: sha, path: sha }));
  const sizeByOid = await blobSizesForOids(unique, cwd);
  const groups = chunkBlobReadsBySizeBudget(entries, (entry) => sizeByOid.get(entry.oid) ?? 0, READ_BLOBS_BATCH_BUDGET_BYTES);
  for (const group of groups) {
    const batch = await gitBufAsync(["cat-file", "--batch"], { cwd, stdin: `${group.map(({ oid }) => oid).join("\n")}
` });
    if (batch.status !== 0) {
      throw new Error(`git cat-file --batch failed: ${batch.stderr}`);
    }
    parseCatFileBatchInto(batch.stdout ?? Buffer.alloc(0), group, out);
  }
  return out;
}
function revListCount(from, to, cwd) {
  const viaFs = revListCountViaLoose(from, to, cwd);
  if (viaFs !== void 0) {
    return viaFs;
  }
  const r = git(["rev-list", `${from}..${to}`, "--count"], { cwd });
  if (r.status !== 0) {
    return 0;
  }
  return parseInt(r.stdout.trim(), 10) || 0;
}
function revListCountViaLoose(from, to, cwd) {
  if (!CONCRETE_OBJECT_ID.test(from) || !CONCRETE_OBJECT_ID.test(to)) {
    return void 0;
  }
  if (from === to) {
    return 0;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return void 0;
  }
  let gitDir;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return void 0;
  }
  const fromReachable = /* @__PURE__ */ new Set();
  const stack = [from];
  while (stack.length > 0) {
    const sha = stack.pop();
    if (fromReachable.has(sha)) {
      continue;
    }
    fromReachable.add(sha);
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return void 0;
    }
    for (const p of commitParentOids(obj.body)) {
      stack.push(p);
    }
  }
  let count = 0;
  const seen = /* @__PURE__ */ new Set();
  const q = [to];
  while (q.length > 0) {
    const sha = q.pop();
    if (seen.has(sha) || fromReachable.has(sha)) {
      continue;
    }
    seen.add(sha);
    count += 1;
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return void 0;
    }
    for (const p of commitParentOids(obj.body)) {
      q.push(p);
    }
  }
  return count;
}
function countCommits(ref, cwd) {
  const r = git(["rev-list", ref, "--count"], { cwd });
  if (r.status !== 0) {
    return 0;
  }
  return parseInt(r.stdout.trim(), 10) || 0;
}
var isAncestorMemo = /* @__PURE__ */ new Map();
function ancestryMemoKey(cwd, a, b) {
  let gd;
  try {
    gd = mainGitDir(cwd);
  } catch {
    gd = cwd;
  }
  return `${gd}\0${a}\0${b}`;
}
function isAncestor(ancestor, descendant, cwd) {
  const key2 = ancestryMemoKey(cwd, ancestor, descendant);
  if (isAncestorMemo.has(key2)) {
    return isAncestorMemo.get(key2);
  }
  const viaFs = isAncestorViaLoose(ancestor, descendant, cwd);
  if (viaFs !== void 0) {
    isAncestorMemo.set(key2, viaFs);
    return viaFs;
  }
  const r = git(["merge-base", "--is-ancestor", ancestor, descendant], { cwd });
  const ok = r.status === 0;
  isAncestorMemo.set(key2, ok);
  return ok;
}
async function isAncestorAsync(ancestor, descendant, cwd) {
  const key2 = ancestryMemoKey(cwd, ancestor, descendant);
  if (isAncestorMemo.has(key2)) {
    return isAncestorMemo.get(key2);
  }
  const viaFs = isAncestorViaLoose(ancestor, descendant, cwd);
  if (viaFs !== void 0) {
    isAncestorMemo.set(key2, viaFs);
    return viaFs;
  }
  const r = await gitAsync(["merge-base", "--is-ancestor", ancestor, descendant], { cwd });
  const ok = r.status === 0;
  isAncestorMemo.set(key2, ok);
  return ok;
}
function isAncestorViaLoose(ancestor, descendant, cwd) {
  if (!CONCRETE_OBJECT_ID.test(ancestor) || !CONCRETE_OBJECT_ID.test(descendant)) {
    return void 0;
  }
  if (ancestor === descendant) {
    return true;
  }
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return void 0;
  }
  let gitDir;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return void 0;
  }
  const seen = /* @__PURE__ */ new Set();
  const stack = [descendant];
  while (stack.length > 0) {
    const sha = stack.pop();
    if (sha === ancestor) {
      return true;
    }
    if (seen.has(sha)) {
      continue;
    }
    seen.add(sha);
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return void 0;
    }
    for (const p of commitParentOids(obj.body)) {
      stack.push(p);
    }
  }
  return false;
}
function remoteRefTip(remote, ref, cwd) {
  const r = git(["ls-remote", remote, ref], { cwd });
  if (r.status !== 0) {
    throw new Error(`git ls-remote ${remote} ${ref} failed: ${r.stderr || r.stdout}`);
  }
  const line = r.stdout.trim().split(/\r?\n/).find(Boolean);
  return line ? line.split(/\s+/)[0] ?? null : null;
}
var firstCommitMemo = /* @__PURE__ */ new Map();
function firstCommit(cwd) {
  let key2;
  try {
    key2 = mainGitDir(cwd);
  } catch {
    key2 = cwd;
  }
  if (firstCommitMemo.has(key2)) {
    return firstCommitMemo.get(key2) ?? null;
  }
  const viaFs = firstCommitViaLooseObjects(cwd);
  if (viaFs !== void 0) {
    firstCommitMemo.set(key2, viaFs);
    return viaFs;
  }
  const r = git(["rev-list", "--max-parents=0", "HEAD"], { cwd });
  if (r.status !== 0) {
    firstCommitMemo.set(key2, null);
    return null;
  }
  const lines = r.stdout.trim().split(/\r?\n/).filter(Boolean);
  const sha = lines[lines.length - 1] ?? null;
  firstCommitMemo.set(key2, sha);
  return sha;
}
function firstCommitViaLooseObjects(cwd) {
  const backend = requireGitBackend();
  if (backend.hasRepo?.(cwd) === true) {
    return void 0;
  }
  let headSha;
  try {
    headSha = readHeadDirect(cwd).sha;
  } catch {
    return void 0;
  }
  if (!headSha) {
    return null;
  }
  let gitDir;
  try {
    gitDir = mainGitDir(cwd);
  } catch {
    return void 0;
  }
  const roots = [];
  const seen = /* @__PURE__ */ new Set();
  const stack = [headSha];
  while (stack.length > 0) {
    const sha = stack.pop();
    if (seen.has(sha)) {
      continue;
    }
    seen.add(sha);
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return void 0;
    }
    const parents = commitParentOids(obj.body);
    if (parents.length === 0) {
      roots.push(sha);
    } else {
      for (const p of parents) {
        stack.push(p);
      }
    }
  }
  if (roots.length === 1) {
    return roots[0];
  }
  return void 0;
}
function commitParentOids(body) {
  const text = body.toString("utf8");
  const parents = [];
  for (const line of text.split(/\r?\n/)) {
    if (line.startsWith("parent ")) {
      parents.push(line.slice(7).trim());
      continue;
    }
    if (line.startsWith("author ")) {
      break;
    }
  }
  return parents;
}
function originUrl(cwd) {
  return localConfigValue(cwd, "remote.origin.url");
}
function repositoryFromRemoteUrl(url) {
  if (!url) {
    return null;
  }
  let remainder = url.trim();
  if (remainder === "") {
    return null;
  }
  const schemeMatch = remainder.match(/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//);
  if (schemeMatch) {
    remainder = remainder.slice(schemeMatch[0].length);
    const slash = remainder.indexOf("/");
    remainder = slash === -1 ? "" : remainder.slice(slash + 1);
  } else {
    const colon = remainder.indexOf(":");
    if (colon !== -1) {
      remainder = remainder.slice(colon + 1);
    }
  }
  remainder = remainder.replace(/\.git$/i, "");
  const segments = remainder.split("/").filter((segment) => segment.length > 0);
  if (segments.length < 2) {
    return null;
  }
  return segments.slice(-2).join("/");
}

// src/merge/mergeCommits.ts
function lsTree(ref, repoRoot) {
  const r = lsTreeRecursiveZCached(ref, repoRoot);
  if (r.status !== 0) {
    throw new Error(`git ls-tree ${ref} failed: ${r.stderr.trim()}`);
  }
  const out = /* @__PURE__ */ new Map();
  for (const record of r.stdout.split("\0")) {
    if (!record) {
      continue;
    }
    const tab = record.indexOf("	");
    if (tab < 0) {
      continue;
    }
    const meta = record.slice(0, tab);
    const p = record.slice(tab + 1);
    const m = meta.match(/^(\d+) (\w+) ([0-9a-f]+)$/);
    if (!m || m[2] !== "blob") {
      continue;
    }
    out.set(p, { mode: m[1], sha: m[3] });
  }
  return out;
}
function blobFrom(entry, cache) {
  if (entry === null) {
    return null;
  }
  const bytes = cache.get(entry.sha);
  if (bytes === void 0 || bytes === null) {
    throw new Error(`git cat-file failed for ${entry.sha}`);
  }
  return bytes;
}
function entryId(entry) {
  return entry === null ? null : `${entry.mode}:${entry.sha}`;
}
function toB64(b) {
  return b === null ? null : b.toString("base64");
}
function tripleHash(base, ours, theirs, baseMode, oursMode, theirsMode) {
  const h = crypto2.createHash("sha256");
  const sides = [
    [base, baseMode],
    [ours, oursMode],
    [theirs, theirsMode]
  ];
  for (const [side, mode] of sides) {
    if (side === null) {
      h.update("\0null\0");
    } else {
      h.update(Buffer.from(`${side.length}:`, "utf8"));
      h.update(side);
    }
    h.update(Buffer.from(`m:${mode ?? "none"}\0`, "utf8"));
  }
  return h.digest("hex");
}
async function mergeCommits(repoRoot, tips, scratchIndex) {
  const { base, ours, theirs } = tips;
  const baseMap = base ? lsTree(base, repoRoot) : /* @__PURE__ */ new Map();
  const oursMap = lsTree(ours, repoRoot);
  const theirsMap = lsTree(theirs, repoRoot);
  const allPaths = /* @__PURE__ */ new Set([...baseMap.keys(), ...oursMap.keys(), ...theirsMap.keys()]);
  const neededShas = /* @__PURE__ */ new Set();
  for (const p of allPaths) {
    const b = baseMap.get(p) ?? null;
    const o = oursMap.get(p) ?? null;
    const t = theirsMap.get(p) ?? null;
    const changedOurs = entryId(o) !== entryId(b);
    const changedTheirs = entryId(t) !== entryId(b);
    if (!changedOurs) {
      if (changedTheirs && t) {
        neededShas.add(t.sha);
      }
      continue;
    }
    if (!changedTheirs) {
      if (o) {
        neededShas.add(o.sha);
      }
      continue;
    }
    if (b) {
      neededShas.add(b.sha);
    }
    if (o) {
      neededShas.add(o.sha);
    }
    if (t) {
      neededShas.add(t.sha);
    }
  }
  const blobCache = await catBlobsBatch([...neededShas], repoRoot);
  const conflicts = [];
  const cleanWrites = [];
  const indexEdits = [];
  for (const p of allPaths) {
    const b = baseMap.get(p) ?? null;
    const o = oursMap.get(p) ?? null;
    const t = theirsMap.get(p) ?? null;
    const changedOurs = entryId(o) !== entryId(b);
    const changedTheirs = entryId(t) !== entryId(b);
    if (!changedOurs) {
      if (changedTheirs) {
        cleanWrites.push({ path: p, bytes: blobFrom(t, blobCache), mode: t?.mode ?? null });
      }
      continue;
    }
    if (!changedTheirs) {
      indexEdits.push({ path: p, entry: o });
      cleanWrites.push({ path: p, bytes: blobFrom(o, blobCache), mode: o?.mode ?? null });
      continue;
    }
    const baseBuf = blobFrom(b, blobCache);
    const oursBuf = blobFrom(o, blobCache);
    const theirsBuf = blobFrom(t, blobCache);
    const outcome2 = mergeTips(repoRoot, { base: baseBuf, ours: oursBuf, theirs: theirsBuf });
    if (outcome2.kind === "clean-delete") {
      indexEdits.push({ path: p, entry: null });
      cleanWrites.push({ path: p, bytes: null, mode: null });
      continue;
    }
    if (outcome2.kind === "clean-write") {
      const mode = (o ?? t)?.mode ?? "100644";
      indexEdits.push({ path: p, mode, bytes: outcome2.bytes });
      cleanWrites.push({ path: p, bytes: outcome2.bytes, mode });
      continue;
    }
    conflicts.push({
      path: p,
      base: toB64(baseBuf),
      ours: toB64(oursBuf),
      theirs: toB64(theirsBuf),
      baseMode: b?.mode ?? null,
      oursMode: o?.mode ?? null,
      theirsMode: t?.mode ?? null,
      markerBytes: outcome2.markerBytes,
      tripleHash: tripleHash(baseBuf, oursBuf, theirsBuf, b?.mode ?? null, o?.mode ?? null, t?.mode ?? null)
    });
  }
  const tree = buildTree2(repoRoot, theirs, indexEdits, scratchIndex);
  return { tree, conflicts, cleanWrites };
}
function buildTree2(repoRoot, seedRef, edits, scratchIndex) {
  const viaFs = buildTreeViaFs(repoRoot, seedRef, edits);
  if (viaFs !== null) {
    return viaFs;
  }
  if (fs.existsSync(scratchIndex)) {
    fs.rmSync(scratchIndex, { force: true });
  }
  const env = { ...process.env, GIT_INDEX_FILE: scratchIndex };
  const rt = git(["read-tree", seedRef], { cwd: repoRoot, env });
  if (rt.status !== 0) {
    throw new Error(`git read-tree ${seedRef} failed: ${rt.stderr.trim()}`);
  }
  for (const e of edits) {
    if ("bytes" in e) {
      const blob = hashObjectStdin(e.bytes, repoRoot);
      const u = git(["update-index", "--add", "--cacheinfo", `${e.mode},${blob},${e.path}`], { cwd: repoRoot, env });
      if (u.status !== 0) {
        throw new Error(`git update-index failed for ${e.path}: ${u.stderr.trim()}`);
      }
    } else if (e.entry === null) {
      const u = git(["update-index", "--force-remove", "--", e.path], { cwd: repoRoot, env });
      if (u.status !== 0) {
        throw new Error(`git update-index --force-remove failed for ${e.path}: ${u.stderr.trim()}`);
      }
    } else {
      const u = git(
        ["update-index", "--add", "--cacheinfo", `${e.entry.mode},${e.entry.sha},${e.path}`],
        { cwd: repoRoot, env }
      );
      if (u.status !== 0) {
        throw new Error(`git update-index failed for ${e.path}: ${u.stderr.trim()}`);
      }
    }
  }
  const wt = git(["write-tree"], { cwd: repoRoot, env });
  if (wt.status !== 0) {
    throw new Error(`git write-tree failed: ${wt.stderr.trim()}`);
  }
  return wt.stdout.trim();
}
function buildTreeViaFs(repoRoot, seedRef, edits) {
  if (requireGitBackend().hasRepo?.(repoRoot) === true) {
    return null;
  }
  try {
    const gitDir = mainGitDir(repoRoot);
    const seed = lsTree(seedRef, repoRoot);
    const map = new Map(seed);
    for (const e of edits) {
      if ("bytes" in e) {
        const blob = hashObjectStdin(e.bytes, repoRoot);
        map.set(e.path, { mode: e.mode, sha: blob });
      } else if (e.entry === null) {
        map.delete(e.path);
      } else {
        map.set(e.path, e.entry);
      }
    }
    return writeBlobPathMapTree(gitDir, map);
  } catch {
    return null;
  }
}
function writeBlobPathMapTree(gitDir, blobs) {
  const root = { files: /* @__PURE__ */ new Map(), dirs: /* @__PURE__ */ new Map() };
  for (const [p, ent] of blobs) {
    const parts = p.split("/").filter(Boolean);
    if (parts.length === 0) {
      throw new Error(`invalid tree path: ${JSON.stringify(p)}`);
    }
    let node = root;
    for (let i = 0; i < parts.length - 1; i += 1) {
      const name = parts[i];
      let child = node.dirs.get(name);
      if (!child) {
        child = { files: /* @__PURE__ */ new Map(), dirs: /* @__PURE__ */ new Map() };
        node.dirs.set(name, child);
      }
      node = child;
    }
    node.files.set(parts[parts.length - 1], ent);
  }
  const writeNode = (node) => {
    const entries = [];
    for (const [name, ent] of node.files) {
      entries.push({ mode: ent.mode, name, oid: ent.sha });
    }
    for (const [name, child] of node.dirs) {
      entries.push({ mode: "40000", name, oid: writeNode(child) });
    }
    const { oid, body } = buildTree(entries);
    writeLoose(gitDir, oid, "tree", body);
    return oid;
  };
  return writeNode(root);
}
function unionChangedPaths(repoRoot, base, ours, theirs) {
  const baseMap = base ? lsTree(base, repoRoot) : /* @__PURE__ */ new Map();
  const oursMap = lsTree(ours, repoRoot);
  const theirsMap = lsTree(theirs, repoRoot);
  const all = /* @__PURE__ */ new Set([...baseMap.keys(), ...oursMap.keys(), ...theirsMap.keys()]);
  const changed = [];
  for (const p of all) {
    const b = entryId(baseMap.get(p) ?? null);
    const o = entryId(oursMap.get(p) ?? null);
    const t = entryId(theirsMap.get(p) ?? null);
    if (o !== b || t !== b) {
      changed.push(p);
    }
  }
  return changed;
}

// src/git/ops.ts
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";

// src/config/schema.ts
var CONFIG_VERSION = 1;
var CHECKOUT_WORKERS_CONFIG_KEY = "checkout.workers";
var CHECKOUT_THRESHOLD_FOR_PARALLELISM_CONFIG_KEY = "checkout.thresholdForParallelism";
var CHECKOUT_WORKERS_DEFAULT = 4;
var CHECKOUT_THRESHOLD_FOR_PARALLELISM_DEFAULT = 1;
var CONFIG_KEYS = [
  "user.name",
  "user.email",
  "pack.client",
  "grits.enabled",
  "sidequest.enabled",
  "sidequest.root",
  "sidequest.setup",
  "sidequest.sparse",
  "sidequest.finishCheck",
  "journal.ringMaxBytes",
  "journal.segmentMaxBytes",
  "journal.outputPreviewCapBytes",
  "journal.undo.maxEntries",
  "journal.undo.maxBytes",
  "journal.undo.minEntries",
  "lifecycleHooks.enabled"
];
var REPO_DEFAULT_CONFIG_KEYS = ["sidequest.root", "sidequest.setup", "sidequest.sparse"];
var CONFIG_DEFAULTS = {
  "user.name": "soda",
  "pack.client": "SODA-CLIENT",
  "grits.enabled": "false",
  "sidequest.enabled": "true",
  "sidequest.setup": "auto",
  "lifecycleHooks.enabled": "true"
};
function isConfigKey(key2) {
  return (
    /* SAFETY: asserted as readonly string[]. */
    CONFIG_KEYS.includes(key2)
  );
}
function isRepoDefaultConfigKey(key2) {
  return (
    /* SAFETY: asserted as readonly string[]. */
    REPO_DEFAULT_CONFIG_KEYS.includes(key2)
  );
}
function emptyConfig() {
  return { version: CONFIG_VERSION };
}
function configValue(config, key2) {
  switch (key2) {
    case "user.name":
      return config.user?.name;
    case "user.email":
      return config.user?.email;
    case "pack.client":
      return config.pack?.client;
    case "grits.enabled":
      return config.grits?.enabled;
    case "sidequest.enabled":
      return config.sidequest?.enabled;
    case "sidequest.root":
      return config.sidequest?.root;
    case "sidequest.setup":
      return config.sidequest?.setup;
    case "sidequest.sparse":
      return config.sidequest?.sparse;
    case "sidequest.finishCheck":
      return config.sidequest?.finishCheck;
    case "journal.ringMaxBytes":
      return config.journal?.ringMaxBytes;
    case "journal.segmentMaxBytes":
      return config.journal?.segmentMaxBytes;
    case "journal.outputPreviewCapBytes":
      return config.journal?.outputPreviewCapBytes;
    case "journal.undo.maxEntries":
      return config.journal?.undo?.maxEntries;
    case "journal.undo.maxBytes":
      return config.journal?.undo?.maxBytes;
    case "journal.undo.minEntries":
      return config.journal?.undo?.minEntries;
    case "lifecycleHooks.enabled":
      return config.lifecycleHooks?.enabled;
  }
}
function setConfigValue(config, key2, value) {
  const next = cloneConfig(config);
  switch (key2) {
    case "user.name":
      next.user = { ...next.user ?? {}, name: value };
      break;
    case "user.email":
      next.user = { ...next.user ?? {}, email: value };
      break;
    case "pack.client":
      next.pack = { ...next.pack ?? {}, client: value };
      break;
    case "grits.enabled":
      next.grits = { ...next.grits ?? {}, enabled: value };
      break;
    case "sidequest.enabled":
      next.sidequest = { ...next.sidequest ?? {}, enabled: value };
      break;
    case "sidequest.root":
      next.sidequest = { ...next.sidequest ?? {}, root: value };
      break;
    case "sidequest.setup":
      next.sidequest = { ...next.sidequest ?? {}, setup: value };
      break;
    case "sidequest.sparse":
      next.sidequest = { ...next.sidequest ?? {}, sparse: value };
      break;
    case "sidequest.finishCheck":
      next.sidequest = { ...next.sidequest ?? {}, finishCheck: value };
      break;
    case "journal.ringMaxBytes":
      next.journal = { ...next.journal ?? {}, ringMaxBytes: value };
      break;
    case "journal.segmentMaxBytes":
      next.journal = { ...next.journal ?? {}, segmentMaxBytes: value };
      break;
    case "journal.outputPreviewCapBytes":
      next.journal = { ...next.journal ?? {}, outputPreviewCapBytes: value };
      break;
    case "journal.undo.maxEntries":
      next.journal = {
        ...next.journal ?? {},
        undo: { ...next.journal?.undo ?? {}, maxEntries: value }
      };
      break;
    case "journal.undo.maxBytes":
      next.journal = {
        ...next.journal ?? {},
        undo: { ...next.journal?.undo ?? {}, maxBytes: value }
      };
      break;
    case "journal.undo.minEntries":
      next.journal = {
        ...next.journal ?? {},
        undo: { ...next.journal?.undo ?? {}, minEntries: value }
      };
      break;
    case "lifecycleHooks.enabled":
      next.lifecycleHooks = { ...next.lifecycleHooks ?? {}, enabled: value };
      break;
  }
  return pruneConfig(next);
}
function unsetConfigValue(config, key2) {
  const next = cloneConfig(config);
  switch (key2) {
    case "user.name":
      if (next.user) {
        delete next.user.name;
      }
      break;
    case "user.email":
      if (next.user) {
        delete next.user.email;
      }
      break;
    case "pack.client":
      if (next.pack) {
        delete next.pack.client;
      }
      break;
    case "grits.enabled":
      if (next.grits) {
        delete next.grits.enabled;
      }
      break;
    case "sidequest.enabled":
      if (next.sidequest) {
        delete next.sidequest.enabled;
      }
      break;
    case "sidequest.root":
      if (next.sidequest) {
        delete next.sidequest.root;
      }
      break;
    case "sidequest.setup":
      if (next.sidequest) {
        delete next.sidequest.setup;
      }
      break;
    case "sidequest.sparse":
      if (next.sidequest) {
        delete next.sidequest.sparse;
      }
      break;
    case "sidequest.finishCheck":
      if (next.sidequest) {
        delete next.sidequest.finishCheck;
      }
      break;
    case "journal.ringMaxBytes":
      if (next.journal) {
        delete next.journal.ringMaxBytes;
      }
      break;
    case "journal.segmentMaxBytes":
      if (next.journal) {
        delete next.journal.segmentMaxBytes;
      }
      break;
    case "journal.outputPreviewCapBytes":
      if (next.journal) {
        delete next.journal.outputPreviewCapBytes;
      }
      break;
    case "journal.undo.maxEntries":
      if (next.journal?.undo) {
        delete next.journal.undo.maxEntries;
      }
      break;
    case "journal.undo.maxBytes":
      if (next.journal?.undo) {
        delete next.journal.undo.maxBytes;
      }
      break;
    case "journal.undo.minEntries":
      if (next.journal?.undo) {
        delete next.journal.undo.minEntries;
      }
      break;
    case "lifecycleHooks.enabled":
      if (next.lifecycleHooks) {
        delete next.lifecycleHooks.enabled;
      }
      break;
  }
  return pruneConfig(next);
}
function parseConfigFile(raw, sourcePath) {
  if (!isRecord(raw)) {
    throw new Error(`config file ${sourcePath} must contain a JSON object.`);
  }
  if (raw.version !== CONFIG_VERSION) {
    throw new Error(`config file ${sourcePath} has unsupported version ${String(raw.version)}.`);
  }
  const out = { version: CONFIG_VERSION };
  const allowedRoot = /* @__PURE__ */ new Set(["version", "repoDefaults", "user", "pack", "grits", "sidequest", "journal", "lifecycleHooks"]);
  for (const key2 of Object.keys(raw)) {
    if (!allowedRoot.has(key2)) {
      throw new Error(`config file ${sourcePath} has unknown root key "${key2}".`);
    }
  }
  if (raw.repoDefaults !== void 0) {
    if (!Array.isArray(raw.repoDefaults)) {
      throw new Error(`config file ${sourcePath} field "repoDefaults" must be an array.`);
    }
    out.repoDefaults = raw.repoDefaults.map((entry, index) => parseRepoDefaultConfigEntry(entry, sourcePath, index));
  }
  if (raw.user !== void 0) {
    if (!isRecord(raw.user)) {
      throw new Error(`config file ${sourcePath} field "user" must be an object.`);
    }
    const allowedUser = /* @__PURE__ */ new Set(["name", "email"]);
    for (const key2 of Object.keys(raw.user)) {
      if (!allowedUser.has(key2)) {
        throw new Error(`config file ${sourcePath} has unknown user key "${key2}".`);
      }
    }
    out.user = {};
    if (raw.user.name !== void 0) {
      out.user.name = parseString(raw.user.name, sourcePath, "user.name");
    }
    if (raw.user.email !== void 0) {
      out.user.email = parseString(raw.user.email, sourcePath, "user.email");
    }
  }
  if (raw.pack !== void 0) {
    if (!isRecord(raw.pack)) {
      throw new Error(`config file ${sourcePath} field "pack" must be an object.`);
    }
    const allowedPack = /* @__PURE__ */ new Set(["client"]);
    for (const key2 of Object.keys(raw.pack)) {
      if (!allowedPack.has(key2)) {
        throw new Error(`config file ${sourcePath} has unknown pack key "${key2}".`);
      }
    }
    out.pack = {};
    if (raw.pack.client !== void 0) {
      out.pack.client = parseString(raw.pack.client, sourcePath, "pack.client");
    }
  }
  if (raw.grits !== void 0) {
    if (!isRecord(raw.grits)) {
      throw new Error(`config file ${sourcePath} field "grits" must be an object.`);
    }
    const allowedGrits = /* @__PURE__ */ new Set(["enabled"]);
    for (const key2 of Object.keys(raw.grits)) {
      if (!allowedGrits.has(key2)) {
        throw new Error(`config file ${sourcePath} has unknown grits key "${key2}".`);
      }
    }
    out.grits = {};
    if (raw.grits.enabled !== void 0) {
      out.grits.enabled = parseBooleanString(raw.grits.enabled, sourcePath, "grits.enabled");
    }
  }
  if (raw.sidequest !== void 0) {
    if (!isRecord(raw.sidequest)) {
      throw new Error(`config file ${sourcePath} field "sidequest" must be an object.`);
    }
    const allowedSidequest = /* @__PURE__ */ new Set(["enabled", "root", "setup", "sparse", "finishCheck"]);
    for (const key2 of Object.keys(raw.sidequest)) {
      if (!allowedSidequest.has(key2)) {
        throw new Error(`config file ${sourcePath} has unknown sidequest key "${key2}".`);
      }
    }
    out.sidequest = {};
    if (raw.sidequest.enabled !== void 0) {
      out.sidequest.enabled = parseBooleanString(raw.sidequest.enabled, sourcePath, "sidequest.enabled");
    }
    if (raw.sidequest.root !== void 0) {
      out.sidequest.root = parseString(raw.sidequest.root, sourcePath, "sidequest.root");
    }
    if (raw.sidequest.setup !== void 0) {
      out.sidequest.setup = parseString(raw.sidequest.setup, sourcePath, "sidequest.setup");
    }
    if (raw.sidequest.sparse !== void 0) {
      out.sidequest.sparse = parseString(raw.sidequest.sparse, sourcePath, "sidequest.sparse");
    }
    if (raw.sidequest.finishCheck !== void 0) {
      out.sidequest.finishCheck = parseString(raw.sidequest.finishCheck, sourcePath, "sidequest.finishCheck");
    }
  }
  if (raw.journal !== void 0) {
    if (!isRecord(raw.journal)) {
      throw new Error(`config file ${sourcePath} field "journal" must be an object.`);
    }
    const allowedJournal = /* @__PURE__ */ new Set(["ringMaxBytes", "segmentMaxBytes", "outputPreviewCapBytes", "undo"]);
    for (const key2 of Object.keys(raw.journal)) {
      if (!allowedJournal.has(key2)) {
        throw new Error(`config file ${sourcePath} has unknown journal key "${key2}".`);
      }
    }
    out.journal = {};
    if (raw.journal.ringMaxBytes !== void 0) {
      out.journal.ringMaxBytes = parseString(raw.journal.ringMaxBytes, sourcePath, "journal.ringMaxBytes");
    }
    if (raw.journal.segmentMaxBytes !== void 0) {
      out.journal.segmentMaxBytes = parseString(
        raw.journal.segmentMaxBytes,
        sourcePath,
        "journal.segmentMaxBytes"
      );
    }
    if (raw.journal.outputPreviewCapBytes !== void 0) {
      out.journal.outputPreviewCapBytes = parseString(
        raw.journal.outputPreviewCapBytes,
        sourcePath,
        "journal.outputPreviewCapBytes"
      );
    }
    if (raw.journal.undo !== void 0) {
      if (!isRecord(raw.journal.undo)) {
        throw new Error(`config file ${sourcePath} field "journal.undo" must be an object.`);
      }
      const allowedUndo = /* @__PURE__ */ new Set(["maxEntries", "maxBytes", "minEntries"]);
      for (const key2 of Object.keys(raw.journal.undo)) {
        if (!allowedUndo.has(key2)) {
          throw new Error(`config file ${sourcePath} has unknown journal.undo key "${key2}".`);
        }
      }
      out.journal.undo = {};
      if (raw.journal.undo.maxEntries !== void 0) {
        out.journal.undo.maxEntries = parseString(
          raw.journal.undo.maxEntries,
          sourcePath,
          "journal.undo.maxEntries"
        );
      }
      if (raw.journal.undo.maxBytes !== void 0) {
        out.journal.undo.maxBytes = parseString(raw.journal.undo.maxBytes, sourcePath, "journal.undo.maxBytes");
      }
      if (raw.journal.undo.minEntries !== void 0) {
        out.journal.undo.minEntries = parseString(
          raw.journal.undo.minEntries,
          sourcePath,
          "journal.undo.minEntries"
        );
      }
    }
  }
  if (raw.lifecycleHooks !== void 0) {
    if (!isRecord(raw.lifecycleHooks)) {
      throw new Error(`config file ${sourcePath} field "lifecycleHooks" must be an object.`);
    }
    const allowedLifecycleHooks = /* @__PURE__ */ new Set(["enabled"]);
    for (const key2 of Object.keys(raw.lifecycleHooks)) {
      if (!allowedLifecycleHooks.has(key2)) {
        throw new Error(`config file ${sourcePath} has unknown lifecycleHooks key "${key2}".`);
      }
    }
    out.lifecycleHooks = {};
    if (raw.lifecycleHooks.enabled !== void 0) {
      out.lifecycleHooks.enabled = parseString(raw.lifecycleHooks.enabled, sourcePath, "lifecycleHooks.enabled");
    }
  }
  return pruneConfig(out);
}
function parseString(value, sourcePath, key2) {
  if (!isRuntimeString(value)) {
    throw new Error(`config file ${sourcePath} field "${key2}" must be a string.`);
  }
  if (value.trim().length === 0) {
    throw new Error(`config file ${sourcePath} field "${key2}" must not be empty.`);
  }
  return value;
}
function parseBooleanString(value, sourcePath, key2) {
  const parsed = parseString(value, sourcePath, key2);
  if (parsed !== "true" && parsed !== "false") {
    throw new Error(`config file ${sourcePath} field "${key2}" must be true or false.`);
  }
  return parsed;
}
function parseRepoDefaultConfigEntry(value, sourcePath, index) {
  const prefix = `repoDefaults[${index}]`;
  if (!isRecord(value)) {
    throw new Error(`config file ${sourcePath} field "${prefix}" must be an object.`);
  }
  const allowedEntry = /* @__PURE__ */ new Set(["match", "values"]);
  for (const key2 of Object.keys(value)) {
    if (!allowedEntry.has(key2)) {
      throw new Error(`config file ${sourcePath} has unknown ${prefix} key "${key2}".`);
    }
  }
  const match = parseString(value.match, sourcePath, `${prefix}.match`);
  if (!isRecord(value.values)) {
    throw new Error(`config file ${sourcePath} field "${prefix}.values" must be an object.`);
  }
  const valueKeys = Object.keys(value.values);
  if (valueKeys.length === 0) {
    throw new Error(`config file ${sourcePath} field "${prefix}.values" must not be empty.`);
  }
  const allowedValues = new Set(REPO_DEFAULT_CONFIG_KEYS);
  const values = {};
  for (const key2 of valueKeys) {
    if (!allowedValues.has(key2)) {
      throw new Error(`config file ${sourcePath} ${prefix}.values cannot set "${key2}".`);
    }
    values[
      /* SAFETY: asserted as RepoDefaultConfigKey. */
      key2
    ] = parseString(value.values[key2], sourcePath, `${prefix}.values.${key2}`);
  }
  return { match, values };
}
function cloneConfig(config) {
  return { ...structuredClone(config), version: CONFIG_VERSION };
}
function pruneConfig(config) {
  const next = cloneConfig(config);
  if (next.user && next.user.name === void 0 && next.user.email === void 0) {
    delete next.user;
  }
  if (next.pack && next.pack.client === void 0) {
    delete next.pack;
  }
  if (next.grits && next.grits.enabled === void 0) {
    delete next.grits;
  }
  if (next.lifecycleHooks && next.lifecycleHooks.enabled === void 0) {
    delete next.lifecycleHooks;
  }
  if (next.sidequest && next.sidequest.enabled === void 0 && next.sidequest.root === void 0 && next.sidequest.setup === void 0 && next.sidequest.sparse === void 0 && next.sidequest.finishCheck === void 0) {
    delete next.sidequest;
  }
  if (next.journal && next.journal.ringMaxBytes === void 0 && next.journal.segmentMaxBytes === void 0 && next.journal.outputPreviewCapBytes === void 0 && next.journal.undo?.maxEntries === void 0 && next.journal.undo?.maxBytes === void 0 && next.journal.undo?.minEntries === void 0) {
    delete next.journal;
  }
  if (next.journal?.undo && next.journal.undo.maxEntries === void 0 && next.journal.undo.maxBytes === void 0 && next.journal.undo.minEntries === void 0) {
    delete next.journal.undo;
  }
  return next;
}
function isRecord(value) {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}

// src/git/lineHistory.ts
function normalizeDiff(raw) {
  const withoutFraming = raw.replace(/^\n+/, "");
  if (withoutFraming.length === 0) {
    return "";
  }
  return withoutFraming.endsWith("\n") ? withoutFraming : `${withoutFraming}
`;
}
function parseFileLineHistory(stdout) {
  if (stdout.length === 0) {
    return [];
  }
  const fields = stdout.replace(/\r\n/g, "\n").split("\0");
  if (fields[0] !== "" || (fields.length - 1) % 5 !== 0) {
    throw new Error("line history output has invalid record framing");
  }
  const revisions = [];
  for (let i = 1; i < fields.length; i += 5) {
    const cl = fields[i];
    const parentsText = fields[i + 1];
    const date = fields[i + 2];
    const description = fields[i + 3];
    const diff = fields[i + 4];
    if (!/^[0-9a-f]{40,64}$/i.test(cl) || !date) {
      throw new Error("line history output has invalid commit metadata");
    }
    const parents = parentsText.length === 0 ? [] : parentsText.split(" ");
    if (parents.some((parent) => !/^[0-9a-f]{40,64}$/i.test(parent))) {
      throw new Error("line history output has invalid parent metadata");
    }
    revisions.push({
      cl,
      parents,
      date,
      description,
      diff: normalizeDiff(diff)
    });
  }
  return revisions;
}

// src/git/ops.ts
function blamePorcelain(params) {
  const tempDir = fs.mkdtempSync(join(tmpdir(), "sd-blame-"));
  const tempPath = join(tempDir, "content.txt");
  try {
    fs.writeFileSync(tempPath, params.content, "utf8");
    return git(["blame", "--line-porcelain", "--contents", tempPath, "--", params.repoRelPath], {
      cwd: params.cwd,
      env: params.env
    });
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
}
function blameRevPath(params) {
  const args = ["blame", "--line-porcelain"];
  if (params.rev) {
    args.push(params.rev);
  }
  args.push("--", params.repoRelPath);
  return git(args, { cwd: params.cwd, env: params.env });
}
function readTree(ref, opts) {
  return git(["read-tree", ref], opts);
}
function updateIndexCacheinfo(mode, blob, repoRel, opts) {
  return git(["update-index", "--add", "--cacheinfo", `${mode},${blob},${repoRel}`], opts);
}
function updateIndexForceRemove(repoRel, opts) {
  return git(["update-index", "--force-remove", repoRel], opts);
}
function updateIndexForceRemovePathspec(repoRel, opts) {
  return git(["update-index", "--force-remove", "--", repoRel], opts);
}
function updateIndexInfo(indexInfo, opts) {
  if (!opts.env || opts.env.GIT_INDEX_FILE === void 0) {
    const viaFs = applyIndexInfoViaFs(opts.cwd, indexInfo);
    if (viaFs) {
      return viaFs;
    }
  }
  return git(["update-index", "--index-info"], { cwd: opts.cwd, env: opts.env, stdin: indexInfo });
}
function writeTree(opts) {
  return git(["write-tree"], opts);
}
function commitTree(extraArgs, tree, message, parents, opts) {
  const viaFs = commitTreeViaFs(extraArgs, tree, message, parents, opts);
  if (viaFs) {
    return viaFs;
  }
  const args = [...extraArgs, "commit-tree", tree, "-m", message];
  for (const p of parents) {
    args.push("-p", p);
  }
  return git(args, opts);
}
function commitTreeViaFs(extraArgs, tree, message, parents, opts) {
  if (requireGitBackend().hasRepo?.(opts.cwd) === true) {
    return null;
  }
  if (!/^[0-9a-f]{40}(?:[0-9a-f]{24})?$/i.test(tree)) {
    return null;
  }
  for (const p of parents) {
    if (!/^[0-9a-f]{40}(?:[0-9a-f]{24})?$/i.test(p)) {
      return null;
    }
  }
  try {
    const overrides = parseGitConfigOverrides(extraArgs);
    const env = opts.env ?? process.env;
    const author = resolveCommitIdentity("AUTHOR", overrides, env, opts.cwd);
    const committer = resolveCommitIdentity("COMMITTER", overrides, env, opts.cwd);
    if (!author || !committer) {
      return null;
    }
    let msg = message;
    if (!msg.endsWith("\n")) {
      msg += "\n";
    }
    const { oid, body } = buildCommit({
      tree: tree.toLowerCase(),
      parents: parents.map((p) => p.toLowerCase()),
      author,
      committer,
      message: msg
    });
    writeLoose(mainGitDir(opts.cwd), oid, "commit", body);
    return { status: 0, stdout: `${oid}
`, stderr: "" };
  } catch {
    return null;
  }
}
function parseGitConfigOverrides(extraArgs) {
  const out = /* @__PURE__ */ new Map();
  for (let i = 0; i < extraArgs.length; i += 1) {
    if (extraArgs[i] !== "-c" || i + 1 >= extraArgs.length) {
      continue;
    }
    i += 1;
    const spec = extraArgs[i];
    const eq = spec.indexOf("=");
    if (eq <= 0) {
      continue;
    }
    out.set(spec.slice(0, eq).trim().toLowerCase(), spec.slice(eq + 1));
  }
  return out;
}
function resolveCommitIdentity(role, overrides, env, cwd) {
  const nameEnv = role === "AUTHOR" ? "GIT_AUTHOR_NAME" : "GIT_COMMITTER_NAME";
  const emailEnv = role === "AUTHOR" ? "GIT_AUTHOR_EMAIL" : "GIT_COMMITTER_EMAIL";
  const dateEnv = role === "AUTHOR" ? "GIT_AUTHOR_DATE" : "GIT_COMMITTER_DATE";
  const name = env[nameEnv] && env[nameEnv].trim() || overrides.get("user.name") || bootstrapConfigEntry(cwd, "user.name")?.value?.trim() || "";
  const email = env[emailEnv] && env[emailEnv].trim() || overrides.get("user.email") || bootstrapConfigEntry(cwd, "user.email")?.value?.trim() || "";
  if (!name || !email) {
    return null;
  }
  const stamped = parseGitDateEnv(env[dateEnv]);
  return { name, email, when: stamped.when, tz: stamped.tz };
}
function parseGitDateEnv(raw) {
  const now = /* @__PURE__ */ new Date();
  const localTz = formatGitTz(now);
  if (!raw || raw.trim() === "") {
    return { when: Math.floor(now.getTime() / 1e3), tz: localTz };
  }
  const trimmed = raw.trim();
  const internal = trimmed.match(/^(\d+)\s+([+-]\d{4})$/);
  if (internal) {
    return { when: Number(internal[1]), tz: internal[2] };
  }
  if (/^\d+$/.test(trimmed)) {
    return { when: Number(trimmed), tz: localTz };
  }
  const parsed = Date.parse(trimmed);
  if (!Number.isNaN(parsed)) {
    const d = new Date(parsed);
    return { when: Math.floor(d.getTime() / 1e3), tz: formatGitTz(d) };
  }
  return { when: Math.floor(now.getTime() / 1e3), tz: localTz };
}
function formatGitTz(d) {
  const offsetMin = -d.getTimezoneOffset();
  const sign = offsetMin >= 0 ? "+" : "-";
  const abs = Math.abs(offsetMin);
  const hh = String(Math.floor(abs / 60)).padStart(2, "0");
  const mm = String(abs % 60).padStart(2, "0");
  return `${sign}${hh}${mm}`;
}
function updateRef(ref, sha, cwd) {
  return git(["update-ref", ref, sha], { cwd });
}
function updateRefNoDeref(ref, sha, cwd, expectedOld) {
  const args = ["update-ref", "--no-deref", ref, sha];
  if (expectedOld) {
    args.push(expectedOld);
  }
  return git(args, { cwd });
}
function remoteBranchesContaining(sha, cwd) {
  return git(["branch", "-r", "--contains", sha], { cwd });
}
function deleteRef(ref, cwd, expectedOld) {
  const viaFs = deleteRefViaFs(ref, cwd, expectedOld);
  if (viaFs) {
    return viaFs;
  }
  const args = ["update-ref", "-d", ref];
  if (expectedOld) {
    args.push(expectedOld);
  }
  return git(args, { cwd });
}
function deleteRefViaFs(ref, cwd, expectedOld) {
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  try {
    const gitDir = mainGitDir(cwd);
    const cur = readRef(gitDir, ref);
    if (cur === null) {
      return { status: 1, stdout: "", stderr: `error: cannot lock ref '${ref}': unable to resolve reference '${ref}'` };
    }
    if (expectedOld !== void 0 && expectedOld.length > 0 && cur.toLowerCase() !== expectedOld.toLowerCase()) {
      return {
        status: 1,
        stdout: "",
        stderr: `fatal: cannot lock ref '${ref}': is at ${cur} but expected ${expectedOld}`
      };
    }
    const refPath = join(gitDir, ...ref.split("/"));
    fs.rmSync(refPath, { force: true });
    return { status: 0, stdout: "", stderr: "" };
  } catch {
    return null;
  }
}
function checkout(target, cwd) {
  return git(["checkout", target], { cwd });
}
function checkoutDetach(target, cwd) {
  return git(["checkout", "--detach", target], { cwd });
}
function checkoutPath(ref, repoRel, cwd) {
  return git(["checkout", ref, "--", repoRel], { cwd });
}
function resetHard(target, cwd) {
  return git(["reset", "--hard", target], { cwd });
}
function resetHardAsync(target, cwd) {
  return gitAsync(["reset", "--hard", target], { cwd });
}
function mergeFfOnly(target, cwd) {
  return gitAsync(["merge", "--ff-only", target], { cwd });
}
function rebaseOnto(newBase, oldBase, branch, cwd) {
  return git(["rebase", "--onto", newBase, oldBase, branch], { cwd });
}
function rebaseAbort(cwd) {
  return git(["rebase", "--abort"], { cwd });
}
function worktreeAddDetachArgs(dir, ref) {
  return [
    "-c",
    `${CHECKOUT_WORKERS_CONFIG_KEY}=${CHECKOUT_WORKERS_DEFAULT}`,
    "-c",
    `${CHECKOUT_THRESHOLD_FOR_PARALLELISM_CONFIG_KEY}=${CHECKOUT_THRESHOLD_FOR_PARALLELISM_DEFAULT}`,
    "worktree",
    "add",
    "--detach",
    dir,
    ref
  ];
}
function worktreeAddNoCheckoutArgs(dir, ref) {
  return ["worktree", "add", "--no-checkout", "--detach", dir, ref];
}
function worktreeAddDetach(dir, ref, cwd) {
  return git(worktreeAddDetachArgs(dir, ref), { cwd });
}
function worktreeAddNoCheckout(dir, ref, cwd) {
  return git(worktreeAddNoCheckoutArgs(dir, ref), { cwd });
}
function sparseCheckoutInitCone(cwd) {
  return git(["sparse-checkout", "init", "--cone"], { cwd });
}
function sparseCheckoutSet(paths, cwd) {
  const sparseResult = git(["sparse-checkout", "set", ...paths], { cwd });
  if (sparseResult.status !== 0) {
    return sparseResult;
  }
  return git(["reset", "--hard", "HEAD"], { cwd });
}
function worktreeRemoveForce(dir, cwd) {
  return git(["worktree", "remove", "--force", dir], { cwd });
}
function worktreeMove(from, to, cwd) {
  return git(["worktree", "move", from, to], { cwd });
}
function worktreePrune(cwd) {
  return git(["worktree", "prune"], { cwd });
}
function worktreeListPorcelain(cwd) {
  const viaFs = worktreeListPorcelainViaFs(cwd);
  if (viaFs) {
    return viaFs;
  }
  return git(["worktree", "list", "--porcelain"], { cwd });
}
function worktreeListPorcelainViaFs(cwd) {
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  try {
    const gitDir = mainGitDir(cwd);
    const main = dirname(gitDir);
    const blocks = [];
    const emit = (worktreePath, headSha, branchRef) => {
      const lines = [`worktree ${worktreePath}`];
      if (headSha) {
        lines.push(`HEAD ${headSha}`);
      }
      if (branchRef) {
        lines.push(`branch ${branchRef}`);
      } else {
        lines.push("detached");
      }
      blocks.push(lines.join("\n"));
    };
    const mainHeadPath = join(gitDir, "HEAD");
    if (fs.existsSync(mainHeadPath)) {
      const { sha, ref } = readHeadFromGitDir(gitDir);
      emit(main, sha, ref);
    }
    const worktreesDir = join(gitDir, "worktrees");
    if (fs.existsSync(worktreesDir)) {
      for (const ent of fs.readdirSync(worktreesDir, { withFileTypes: true })) {
        if (!ent.isDirectory()) {
          continue;
        }
        const wtGit = join(worktreesDir, ent.name);
        const gitdirFile = join(wtGit, "gitdir");
        if (!fs.existsSync(gitdirFile)) {
          continue;
        }
        const gitdirRaw = fs.readFileSync(gitdirFile, "utf8").trim();
        const wtPath = dirname(gitdirRaw);
        if (wtPath === main) {
          continue;
        }
        const { sha, ref } = readHeadFromGitDir(wtGit);
        emit(wtPath, sha, ref);
      }
    }
    return { status: 0, stdout: blocks.length > 0 ? `${blocks.join("\n\n")}
` : "", stderr: "" };
  } catch {
    return null;
  }
}
function readHeadFromGitDir(gitDir) {
  const head = fs.readFileSync(join(gitDir, "HEAD"), "utf8").trim();
  if (head.startsWith("ref: ")) {
    const ref = head.slice(5).trim();
    const loose = join(gitDir, ...ref.split("/"));
    if (fs.existsSync(loose)) {
      const sha = fs.readFileSync(loose, "utf8").trim();
      return { sha: /^[0-9a-f]{40,64}$/i.test(sha) ? sha : null, ref };
    }
    try {
      const commonFile = join(gitDir, "commondir");
      if (fs.existsSync(commonFile)) {
        const commonRel = fs.readFileSync(commonFile, "utf8").trim();
        const common = commonRel.startsWith("/") || /^[A-Za-z]:[\\/]/.test(commonRel) ? commonRel : join(gitDir, commonRel);
        const commonLoose = join(common, ...ref.split("/"));
        if (fs.existsSync(commonLoose)) {
          const sha = fs.readFileSync(commonLoose, "utf8").trim();
          return { sha: /^[0-9a-f]{40,64}$/i.test(sha) ? sha : null, ref };
        }
      }
    } catch {
    }
    return { sha: null, ref };
  }
  return { sha: /^[0-9a-f]{40,64}$/i.test(head) ? head : null, ref: null };
}
function tagCreate(name, cwd) {
  return git(["tag", name], { cwd });
}
function tagAnnotated(name, message, cwd) {
  return git(["tag", "-a", name, "-m", message], { cwd });
}
function tagList(pattern, cwd) {
  return git(pattern ? ["tag", "--list", pattern] : ["tag", "--list"], { cwd });
}
function tagDelete(name, cwd) {
  return git(["tag", "-d", name], { cwd });
}
function statusPorcelain(cwd) {
  const viaFs = statusPorcelainV1ZViaFs(cwd);
  if (viaFs && viaFs.status === 0) {
    const lines = viaFs.stdout.split("\0").filter((e) => e.length > 0);
    return { status: 0, stdout: lines.length > 0 ? `${lines.join("\n")}
` : "", stderr: "" };
  }
  return git(["status", "--porcelain"], { cwd });
}
function lsTreeNameOnly(ref, cwd) {
  const z = lsTreeNameOnlyZ(ref, cwd);
  if (z.status !== 0) {
    return z;
  }
  const names = z.stdout.split("\0").filter((n) => n.length > 0);
  return { status: 0, stdout: names.length > 0 ? `${names.join("\n")}
` : "", stderr: z.stderr };
}
function lsTreeNameOnlyZ(ref, cwd) {
  const full = lsTreeRecursiveZCached(ref, cwd);
  if (full.status !== 0) {
    return full;
  }
  if (full.stdout.length === 0) {
    return full;
  }
  const names = [];
  for (const entry of full.stdout.split("\0")) {
    if (!entry) {
      continue;
    }
    const tab = entry.indexOf("	");
    if (tab < 0) {
      return git(["ls-tree", "-r", "--name-only", "-z", ref], { cwd });
    }
    names.push(entry.slice(tab + 1));
  }
  return { status: 0, stdout: names.length > 0 ? `${names.join("\0")}\0` : "", stderr: "" };
}
function lsTreeRecursiveZ(ref, cwd) {
  return lsTreeRecursiveZCached(ref, cwd);
}
function lsTreePath(commit, repoRel, cwd) {
  const z = lsTreeInfoZBatched(commit, [repoRel], cwd);
  if (z.status !== 0) {
    return z;
  }
  const entry = z.stdout.split("\0").find((e) => e.length > 0) ?? "";
  return { status: 0, stdout: entry.length > 0 ? `${entry}
` : "", stderr: z.stderr };
}
function lsTreeInfoZ(commit, paths, cwd) {
  return lsTreeInfoZBatched(commit, paths, cwd);
}
function mkTree(cwd) {
  return git(["mktree"], { cwd, stdin: "" });
}
function show(args, cwd) {
  return git(["show", ...args], { cwd });
}
function logFormat(args, cwd) {
  return git(["log", ...args], { cwd });
}
function fileLogPickaxe(params) {
  const args = [
    `-${params.max}`,
    "--pretty=format:%H%x09%s%x09%ad",
    "--date=iso-strict",
    "-S",
    params.text,
    ...params.follow ? ["--follow"] : [],
    "--",
    params.repoRelPath
  ];
  return logFormat(args, params.cwd);
}
function fileLineHistory(params) {
  const head = revParse("HEAD", params.cwd);
  if (!head) {
    return {
      ok: false,
      status: 128,
      error: "cannot resolve HEAD"
    };
  }
  const result = logFormat([
    `-${params.max}`,
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--format=%x00%H%x00%P%x00%aI%x00%s%x00",
    `-L${params.start},${params.end}:${params.repoRelPath}`
  ], params.cwd);
  if (result.status !== 0) {
    return {
      ok: false,
      status: result.status,
      error: (result.stderr || result.stdout || "unknown git line history error").trim()
    };
  }
  try {
    return {
      ok: true,
      startCl: head,
      revisions: parseFileLineHistory(result.stdout)
    };
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    return {
      ok: false,
      status: 128,
      error: `cannot parse git line history: ${detail}`
    };
  }
}
function revListParents(sha, cwd) {
  return git(["rev-list", "--parents", "-n", "1", sha], { cwd });
}
function revListObjects(range, cwd) {
  return git(["rev-list", "--objects", range], { cwd });
}
function objectSizes(oids, cwd) {
  const out = /* @__PURE__ */ new Map();
  if (oids.length === 0) {
    return out;
  }
  const unique = [];
  const seen = /* @__PURE__ */ new Set();
  for (const oid of oids) {
    if (!oid || seen.has(oid)) {
      continue;
    }
    seen.add(oid);
    unique.push(oid);
  }
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const gitDir = mainGitDir(cwd);
      let allLoose = true;
      for (const oid of unique) {
        if (!/^[0-9a-f]{40,64}$/i.test(oid)) {
          allLoose = false;
          break;
        }
        const obj = readLoose(gitDir, oid.toLowerCase());
        if (!obj) {
          allLoose = false;
          break;
        }
        out.set(oid, obj.body.length);
      }
      if (allLoose) {
        return out;
      }
      out.clear();
    } catch {
      out.clear();
    }
  }
  const stdin = `${unique.join("\n")}
`;
  const r = git(["cat-file", "--batch-check"], { cwd, stdin });
  if (r.status !== 0) {
    return out;
  }
  for (const line of r.stdout.split(/\r?\n/)) {
    if (!line || line.endsWith(" missing")) {
      continue;
    }
    const m = line.match(/^([0-9a-f]{40,64}) (\S+) (\d+)$/);
    if (!m) {
      continue;
    }
    out.set(m[1], Number.parseInt(m[3], 10));
  }
  return out;
}
function diffNameStatusZ(range, cwd) {
  const m = range.match(/^([0-9a-f]{40,64})\.{2,3}([0-9a-f]{40,64})$/i);
  if (m) {
    const viaFs = diffNameStatusZBetweenViaFs(m[1], m[2], cwd);
    if (viaFs) {
      return viaFs;
    }
  }
  return git(["diff", "-z", "--name-status", "--no-renames", range], { cwd });
}
function diffNameStatusZBetween(left, right, cwd) {
  const viaFs = diffNameStatusZBetweenViaFs(left, right, cwd);
  if (viaFs) {
    return viaFs;
  }
  return git(["diff", "-z", "--name-status", "--no-renames", left, right], { cwd });
}
function diffNoIndex(left, right, cwd) {
  return git(["diff", "--no-index", "--no-color", "--", left, right], { cwd });
}
function diffUnmergedNames(cwd) {
  return git(["diff", "--name-only", "--diff-filter=U"], { cwd });
}
function diffCachedQuiet(repoRel, cwd) {
  return git(["diff", "--cached", "--quiet", "HEAD", "--", repoRel], { cwd });
}
function diffCachedNamesZ(cwd) {
  const viaFs = diffCachedNamesZViaFs(cwd);
  if (viaFs) {
    return viaFs;
  }
  return git(["diff", "--cached", "--name-only", "-z", "--no-renames", "--ignore-submodules=all"], { cwd });
}
function catFileType(sha, cwd) {
  if (/^[0-9a-f]{40,64}$/i.test(sha)) {
    try {
      const obj = readLoose(mainGitDir(cwd), sha.toLowerCase());
      if (obj) {
        return { status: 0, stdout: `${obj.type}
`, stderr: "" };
      }
    } catch {
    }
  }
  return git(["cat-file", "-t", sha], { cwd });
}
function configShowOrigin(key2, cwd) {
  return git(["config", "--show-origin", "--get", key2], { cwd });
}
var mergeBaseMemo = /* @__PURE__ */ new Map();
function mergeBase(a, b, cwd) {
  let gd;
  try {
    gd = mainGitDir(cwd);
  } catch {
    gd = cwd;
  }
  const key2 = `${gd}\0${a}\0${b}`;
  const hit = mergeBaseMemo.get(key2);
  if (hit) {
    return hit;
  }
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    const viaFs = mergeBaseViaLoose(a, b, gd);
    if (viaFs) {
      mergeBaseMemo.set(key2, viaFs);
      return viaFs;
    }
  }
  const result = git(["merge-base", a, b], { cwd });
  mergeBaseMemo.set(key2, result);
  return result;
}
function mergeBaseViaLoose(a, b, gitDir) {
  if (!/^[0-9a-f]{40,64}$/i.test(a) || !/^[0-9a-f]{40,64}$/i.test(b)) {
    return null;
  }
  const left = a.toLowerCase();
  const right = b.toLowerCase();
  if (left === right) {
    return { status: 0, stdout: `${left}
`, stderr: "" };
  }
  const fromA = /* @__PURE__ */ new Set();
  const stack = [left];
  while (stack.length > 0) {
    const sha = stack.pop();
    if (fromA.has(sha)) {
      continue;
    }
    fromA.add(sha);
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return null;
    }
    for (const p of commitParentsFromBody(obj.body)) {
      stack.push(p);
    }
  }
  const seen = /* @__PURE__ */ new Set();
  const q = [right];
  while (q.length > 0) {
    const sha = q.shift();
    if (seen.has(sha)) {
      continue;
    }
    seen.add(sha);
    if (fromA.has(sha)) {
      return { status: 0, stdout: `${sha}
`, stderr: "" };
    }
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return null;
    }
    for (const p of commitParentsFromBody(obj.body)) {
      q.push(p);
    }
  }
  return { status: 1, stdout: "", stderr: "" };
}
function commitParentsFromBody(body) {
  const parents = [];
  for (const line of body.toString("utf8").split(/\r?\n/)) {
    if (line.startsWith("parent ")) {
      parents.push(line.slice(7).trim().toLowerCase());
    }
  }
  return parents;
}
function statusPorcelainV1Z(cwd) {
  const viaFs = statusPorcelainV1ZViaFs(cwd);
  if (viaFs) {
    return viaFs;
  }
  return git(
    ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
    { cwd }
  );
}
function statusPorcelainV1ZScoped(cwd, pathspecs) {
  if (pathspecs.length === 0) {
    return statusPorcelainV1Z(cwd);
  }
  const viaFs = statusPorcelainV1ZViaFs(cwd);
  if (viaFs && viaFs.status === 0) {
    const keep = (rel) => pathspecs.some((spec) => rel === spec || rel.startsWith(`${spec.replace(/\/$/, "")}/`));
    const filtered = viaFs.stdout.split("\0").filter((entry) => {
      if (!entry) {
        return false;
      }
      const pathPart = entry.startsWith("?? ") ? entry.slice(3) : entry.slice(3);
      return keep(pathPart);
    });
    return {
      status: 0,
      stdout: filtered.length > 0 ? `${filtered.join("\0")}\0` : "",
      stderr: ""
    };
  }
  const base = ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"];
  const literal = pathspecs.map((p) => `:(literal)${p}`);
  const args = literal.length > 0 ? [...base, "--", ...literal] : base;
  return git(args, { cwd });
}
function statusPorcelainIgnoredV1Z(cwd) {
  return git(
    ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignored", "--ignore-submodules=all"],
    { cwd }
  );
}
function statusBranchV2Z(cwd) {
  const viaFs = statusBranchV2ZViaFs(cwd);
  if (viaFs) {
    return viaFs;
  }
  return git(
    ["status", "--porcelain=v2", "--branch", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
    { cwd }
  );
}
async function statusBranchV2ZStream(cwd, onText) {
  const viaFs = statusBranchV2ZViaFs(cwd);
  if (viaFs) {
    if (viaFs.stdout) {
      onText(viaFs.stdout);
    }
    return { status: viaFs.status, stderr: viaFs.stderr };
  }
  return gitStreamAsync(
    ["status", "--porcelain=v2", "--branch", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
    { cwd },
    onText
  );
}
async function statusPorcelainV1ZStream(cwd, onText) {
  const viaFs = statusPorcelainV1ZViaFs(cwd);
  if (viaFs) {
    if (viaFs.stdout) {
      onText(viaFs.stdout);
    }
    return { status: viaFs.status, stderr: viaFs.stderr };
  }
  return gitStreamAsync(
    ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
    { cwd },
    onText
  );
}
async function statusPorcelainV1ZScopedStream(cwd, pathspecs, onText) {
  if (pathspecs.length === 0) {
    return statusPorcelainV1ZStream(cwd, onText);
  }
  const scoped = statusPorcelainV1ZScoped(cwd, pathspecs);
  if (scoped.status === 0 && !scoped.stderr) {
    if (scoped.stdout) {
      onText(scoped.stdout);
    }
    return { status: scoped.status, stderr: scoped.stderr };
  }
  const base = ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"];
  const literal = pathspecs.map((p) => `:(literal)${p}`);
  const args = literal.length > 0 ? [...base, "--", ...literal] : base;
  return gitStreamAsync(args, { cwd }, onText);
}
function showBlobBuf(spec, cwd) {
  const viaFs = showBlobBufViaLoose(spec, cwd);
  if (viaFs) {
    return viaFs;
  }
  return gitBuf(["show", spec], { cwd });
}
function showBlobBufViaLoose(spec, cwd) {
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  try {
    const gitDir = mainGitDir(cwd);
    if (/^[0-9a-f]{40,64}$/i.test(spec)) {
      const obj = readLoose(gitDir, spec.toLowerCase());
      if (!obj) {
        return null;
      }
      if (obj.type !== "blob") {
        return { status: 128, stdout: Buffer.alloc(0), stderr: "not a blob\n" };
      }
      return { status: 0, stdout: obj.body, stderr: "" };
    }
    const colon = spec.indexOf(":");
    if (colon <= 0) {
      return null;
    }
    const revRaw = spec.slice(0, colon);
    const repoPath = spec.slice(colon + 1);
    if (repoPath.includes("\0")) {
      return null;
    }
    const rev = /^[0-9a-f]{40,64}$/i.test(revRaw) ? revRaw.toLowerCase() : revParse(revRaw, cwd);
    if (!rev || !/^[0-9a-f]{40,64}$/i.test(rev)) {
      return null;
    }
    const commit = readLoose(gitDir, rev.toLowerCase());
    if (!commit || commit.type !== "commit") {
      return null;
    }
    const treeMatch = commit.body.toString("utf8").match(/^tree ([0-9a-f]{40,64})/m);
    if (!treeMatch) {
      return null;
    }
    const blob = lookupPathInTree(gitDir, treeMatch[1], repoPath.split("/").filter(Boolean));
    if (blob === void 0) {
      return null;
    }
    if (blob === null) {
      return { status: 128, stdout: Buffer.alloc(0), stderr: "path not in tree\n" };
    }
    return { status: 0, stdout: blob, stderr: "" };
  } catch {
    return null;
  }
}
function lookupPathInTree(gitDir, treeOid, parts) {
  if (parts.length === 0) {
    return void 0;
  }
  const oidHexLen = treeOid.length;
  const oidByteLen = oidHexLen / 2;
  if (oidByteLen !== 20 && oidByteLen !== 32) {
    return void 0;
  }
  let oid = treeOid.toLowerCase();
  for (let i = 0; i < parts.length; i += 1) {
    const tree = readLoose(gitDir, oid);
    if (!tree || tree.type !== "tree") {
      return void 0;
    }
    const want = parts[i];
    let next = null;
    let offset = 0;
    const body = tree.body;
    while (offset < body.length) {
      const sp = body.indexOf(32, offset);
      if (sp < 0) {
        return void 0;
      }
      const mode = body.toString("utf8", offset, sp);
      const nul = body.indexOf(0, sp + 1);
      if (nul < 0 || nul + 1 + oidByteLen > body.length) {
        return void 0;
      }
      const name = body.toString("utf8", sp + 1, nul);
      const hash = body.subarray(nul + 1, nul + 1 + oidByteLen).toString("hex");
      offset = nul + 1 + oidByteLen;
      if (name === want) {
        next = { mode, hash };
        break;
      }
    }
    if (!next) {
      return null;
    }
    if (i === parts.length - 1) {
      if (!next.mode.startsWith("100")) {
        return null;
      }
      const blob = readLoose(gitDir, next.hash);
      if (!blob || blob.type !== "blob") {
        return void 0;
      }
      return blob.body;
    }
    if (next.mode !== "40000" && next.mode !== "040000") {
      return null;
    }
    oid = next.hash;
  }
  return null;
}
async function showBlobBufAsync(spec, cwd) {
  const viaFs = showBlobBufViaLoose(spec, cwd);
  if (viaFs) {
    return viaFs;
  }
  return gitBufAsync(["show", spec], { cwd });
}

// src/git/divergence.ts
var ReconcileError = class extends Error {
  code;
  paths;
  ours;
  theirs;
  base;
  constructor(code, message, paths = [], details = {}) {
    super(message);
    this.name = "ReconcileError";
    this.code = code;
    this.paths = paths;
    this.ours = details.ours;
    this.theirs = details.theirs;
    this.base = details.base;
  }
};
function fetchUpstream(remote, branch, cwd) {
  const fr = git(["fetch", "--quiet", remote, branch], { cwd });
  return classifyFetchResult(fr, cwd);
}
async function fetchUpstreamAsync(remote, branch, cwd) {
  const fr = await gitAsync(["fetch", "--quiet", remote, branch], { cwd });
  return classifyFetchResult(fr, cwd);
}
function classifyFetchResult(fr, cwd) {
  if (fr.status === 0) {
    return { kind: "ok", tip: resolveCommit("FETCH_HEAD", cwd) };
  }
  if (/couldn't find remote ref|no such ref|not our ref|matches more than one/i.test(fr.stderr)) {
    return { kind: "missing" };
  }
  return { kind: "fatal", stderr: fr.stderr };
}
function inspectReconcilePlan(repoRoot, ours, theirs) {
  const mergeBaseSha = mergeBase2(ours, theirs, repoRoot);
  const inspection = {
    current: ours,
    incoming: theirs,
    mergeBase: mergeBaseSha,
    ahead: revListCount(theirs, ours, repoRoot),
    behind: revListCount(ours, theirs, repoRoot),
    unionedPaths: [],
    oursOnlyPaths: [],
    theirsOnlyPaths: [],
    conflictPaths: []
  };
  if (!mergeBaseSha) {
    return inspection;
  }
  const plan = planReconcile(
    lsTreeBlobs(mergeBaseSha, repoRoot),
    lsTreeBlobs(ours, repoRoot),
    lsTreeBlobs(theirs, repoRoot),
    repoRoot
  );
  inspection.unionedPaths = plan.unionedPaths;
  inspection.oursOnlyPaths = plan.oursOnlyPaths;
  inspection.theirsOnlyPaths = plan.theirsOnlyPaths;
  inspection.conflictPaths = plan.conflicts;
  return inspection;
}
function emitProgress(onProgress, command, phase, message, details = {}) {
  onProgress?.({ command, phase, message, ...details });
}
async function reconcileBranch(opts) {
  const remote = opts.remote ?? "origin";
  const branch = opts.branch;
  const cwd = opts.repoRoot;
  const doFetch = opts.fetch ?? true;
  const publish = opts.publish;
  const force = opts.force ?? false;
  const label = opts.commandLabel ?? "sync";
  const upstreamLabel = opts.upstreamRef ?? `${remote}/${branch}`;
  const localRef = opts.localRef ?? `refs/heads/${branch}`;
  const maxAttempts = opts.maxAttempts ?? 50;
  const deadlineMs = opts.deadlineMs ?? 6e4;
  const startedAt = Date.now();
  let attempts = 0;
  const ours = revParse(localRef, cwd);
  if (!ours) {
    throw new ReconcileError("no-upstream", `sd ${label}: local branch ${branch} has no commits.`);
  }
  const treeCache = /* @__PURE__ */ new Map();
  const lsTreeBlobsCached = (sha) => {
    const cached = treeCache.get(sha);
    if (cached) {
      return cached;
    }
    const map = lsTreeBlobs(sha, cwd);
    treeCache.set(sha, map);
    return map;
  };
  for (; ; ) {
    attempts += 1;
    const emit = (phase, message, details = {}) => {
      emitProgress(opts.onProgress, label, phase, message, { attempt: attempts, ...details });
    };
    if (attempts > maxAttempts || Date.now() - startedAt > deadlineMs) {
      throw new ReconcileError(
        "exhausted",
        `sd ${label}: could not converge with ${upstreamLabel} after ${attempts - 1} attempt(s).`
      );
    }
    if (attempts > 1) {
      emit("retry", "retrying after remote contention");
      await sleep(backoffMs(attempts));
    }
    emit("fetch", `fetching ${upstreamLabel}`);
    const theirs = await learnUpstreamTip(doFetch, remote, branch, upstreamLabel, cwd, label);
    emit("classify", `comparing local branch with ${upstreamLabel}`);
    if (theirs === null) {
      if (!publish) {
        return outcome("ahead", branch, remote, upstreamLabel, ours, null, false, false, attempts);
      }
      emit("push", `publishing to ${remote}/${branch}`);
      const pr = await pushFfAsync(remote, ours, branch, cwd);
      if (pr.kind === "ok") {
        return outcome("published", branch, remote, upstreamLabel, ours, null, true, false, attempts);
      }
      if (pr.kind === "retry") {
        emit("retry", "remote advanced, retrying");
        continue;
      }
      throw new ReconcileError("push-failed", pushFailedMessage(label, remote, branch, pr.stderr));
    }
    if (ours === theirs) {
      return outcome("up-to-date", branch, remote, upstreamLabel, ours, theirs, false, false, attempts);
    }
    if (isAncestor(theirs, ours, cwd)) {
      if (!publish) {
        return outcome("ahead", branch, remote, upstreamLabel, ours, theirs, false, false, attempts);
      }
      emit("push", `publishing to ${remote}/${branch}`);
      const pr = await pushFfAsync(remote, ours, branch, cwd);
      if (pr.kind === "ok") {
        return outcome("already-ahead", branch, remote, upstreamLabel, ours, theirs, true, false, attempts);
      }
      if (pr.kind === "retry") {
        emit("retry", "remote advanced, retrying");
        continue;
      }
      throw new ReconcileError("push-failed", pushFailedMessage(label, remote, branch, pr.stderr));
    }
    if (isAncestor(ours, theirs, cwd)) {
      opts.worktreeGuard?.();
      emit("worktree", "updating working tree");
      if (opts.advanceLocal) {
        await opts.advanceLocal(theirs, ours);
      } else {
        await applyToWorktree(theirs, force, cwd, label);
      }
      return outcome("fast-forward", branch, remote, upstreamLabel, theirs, theirs, false, true, attempts);
    }
    const base = mergeBase2(ours, theirs, cwd);
    if (!base) {
      throw new ReconcileError(
        "unrelated-histories",
        `sd ${label}: ${branch} and ${upstreamLabel} have no common ancestor.`
      );
    }
    const plan = planReconcile(
      lsTreeBlobsCached(base),
      lsTreeBlobsCached(ours),
      lsTreeBlobsCached(theirs),
      cwd
    );
    if (plan.conflicts.length > 0) {
      throw new ReconcileError(
        "conflict",
        `sd ${label}: aborting on ${plan.conflicts.length} conflicting path(s).`,
        plan.conflicts,
        { ours, theirs, base }
      );
    }
    const mergeTotal = plan.unionedPaths.length + plan.oursOnlyPaths.length + plan.theirsOnlyPaths.length;
    emit("merge", "merging changed files", { current: 0, total: mergeTotal, fraction: mergeTotal > 0 ? 0 : 1 });
    opts.worktreeGuard?.();
    const merged = buildMerged(plan, {
      theirs,
      ours,
      branch,
      upstreamLabel,
      scratchIndex: opts.scratchIndex,
      cwd,
      label
    });
    if (publish) {
      emit("push", `publishing to ${remote}/${branch}`);
      const pr = await pushFfAsync(remote, merged, branch, cwd);
      if (pr.kind === "retry") {
        emit("retry", "remote advanced, retrying");
        continue;
      }
      if (pr.kind !== "ok") {
        throw new ReconcileError("push-failed", pushFailedMessage(label, remote, branch, pr.stderr));
      }
    }
    emit("worktree", "updating working tree");
    if (opts.advanceLocal) {
      await opts.advanceLocal(merged, ours);
    } else {
      await applyToWorktree(merged, force, cwd, label);
    }
    return outcome(
      "reconciled",
      branch,
      remote,
      upstreamLabel,
      merged,
      theirs,
      publish,
      true,
      attempts,
      plan
    );
  }
}
async function applyToWorktree(target, force, cwd, label) {
  if (force) {
    const r2 = await gitAsync(["reset", "--hard", target], { cwd });
    if (r2.status !== 0) {
      throw new ReconcileError("worktree-blocked", `sd ${label}: failed to update the working tree: ${r2.stderr.trim()}`);
    }
    return;
  }
  const r = await gitAsync(["merge", "--ff-only", target], { cwd });
  if (r.status !== 0) {
    throw new ReconcileError(
      "worktree-blocked",
      `sd ${label}: cannot update the working tree: ${r.stderr.trim()}`
    );
  }
}
async function learnUpstreamTip(doFetch, remote, branch, upstreamLabel, cwd, label) {
  if (!doFetch) {
    return resolveCommit(upstreamLabel, cwd);
  }
  const fr = await fetchUpstreamAsync(remote, branch, cwd);
  if (fr.kind === "ok") {
    return fr.tip;
  }
  if (fr.kind === "missing") {
    return null;
  }
  throw new ReconcileError(
    "fetch-failed",
    fr.stderr.trim() || `sd ${label}: git fetch ${remote} ${branch} failed.`
  );
}
function pushFf(remote, sha, branch, cwd) {
  const r = git(["push", remote, `${sha}:refs/heads/${branch}`], { cwd });
  return classifyPushAttempt(r);
}
async function pushFfAsync(remote, sha, branch, cwd) {
  const r = await gitAsync(["push", remote, `${sha}:refs/heads/${branch}`], { cwd });
  return classifyPushAttempt(r);
}
function classifyPushAttempt(r) {
  if (r.status === 0) {
    return { kind: "ok", stderr: "" };
  }
  const s = r.stderr.toLowerCase();
  const contention = /\bfetch first\b|non-fast-forward|stale info|cannot lock ref|failed to lock|unable to (?:create|update) ['"]?ref|reference already exists/;
  if (contention.test(s)) {
    return { kind: "retry", stderr: r.stderr };
  }
  return { kind: "fatal", stderr: r.stderr };
}
function pushForceWithLease(remote, sha, branch, expectedOld, cwd) {
  const r = git(
    ["push", `--force-with-lease=refs/heads/${branch}:${expectedOld}`, remote, `${sha}:refs/heads/${branch}`],
    { cwd }
  );
  return classifyLeasePushAttempt(r);
}
async function pushForceWithLeaseAsync(remote, sha, branch, expectedOld, cwd) {
  const r = await gitAsync(
    ["push", `--force-with-lease=refs/heads/${branch}:${expectedOld}`, remote, `${sha}:refs/heads/${branch}`],
    { cwd }
  );
  return classifyLeasePushAttempt(r);
}
function classifyLeasePushAttempt(r) {
  if (r.status === 0) {
    return { kind: "ok", stderr: "" };
  }
  const s = r.stderr.toLowerCase();
  if (/stale info|fetch first|non-fast-forward|cannot lock ref|failed to lock/.test(s)) {
    return { kind: "retry", stderr: r.stderr };
  }
  return { kind: "fatal", stderr: r.stderr };
}
function pushFailedMessage(label, remote, branch, stderr) {
  const detail = stderr.trim();
  const base = `sd ${label}: push to ${remote}/${branch} was rejected`;
  return detail ? `${base}: ${detail}` : `${base}.`;
}
function lsTreeBlobs(ref, cwd) {
  const r = lsTreeRecursiveZCached(ref, cwd);
  if (r.status !== 0) {
    throw new Error(`git ls-tree ${ref} failed: ${r.stderr.trim()}`);
  }
  const out = /* @__PURE__ */ new Map();
  for (const record of r.stdout.split("\0")) {
    if (!record) {
      continue;
    }
    const tab = record.indexOf("	");
    if (tab < 0) {
      continue;
    }
    const meta = record.slice(0, tab);
    const p = record.slice(tab + 1);
    const m = meta.match(/^(\d+) (\w+) ([0-9a-f]+)$/);
    if (!m || m[2] !== "blob") {
      continue;
    }
    out.set(p, { mode: m[1], sha: m[3] });
  }
  return out;
}
function mergeBase2(a, b, cwd) {
  const r = git(["merge-base", a, b], { cwd });
  if (r.status !== 0) {
    return null;
  }
  return r.stdout.trim() || null;
}
function planReconcile(baseMap, oursMap, theirsMap, cwd) {
  const plan = {
    applyOurs: [],
    unioned: [],
    oursOnlyPaths: [],
    theirsOnlyPaths: [],
    unionedPaths: [],
    conflicts: []
  };
  const allPaths = /* @__PURE__ */ new Set([
    ...baseMap.keys(),
    ...oursMap.keys(),
    ...theirsMap.keys()
  ]);
  for (const p of allPaths) {
    const b = baseMap.get(p) ?? null;
    const o = oursMap.get(p) ?? null;
    const t = theirsMap.get(p) ?? null;
    const changedOurs = (o?.sha ?? null) !== (b?.sha ?? null);
    const changedTheirs = (t?.sha ?? null) !== (b?.sha ?? null);
    if (!changedOurs) {
      if (changedTheirs) {
        plan.theirsOnlyPaths.push(p);
      }
      continue;
    }
    if (!changedTheirs) {
      plan.applyOurs.push({ path: p, entry: o });
      plan.oursOnlyPaths.push(p);
      continue;
    }
    if (o && t && o.sha === t.sha) {
      continue;
    }
    const union = tryAppendUnion(b, o, t, cwd);
    if (union) {
      plan.unioned.push({ path: p, content: union, mode: t?.mode ?? o?.mode ?? "100644" });
      plan.unionedPaths.push(p);
      continue;
    }
    const merged = tryCleanMerge(b, o, t, cwd);
    if (merged) {
      plan.unioned.push({ path: p, content: merged.content, mode: merged.mode });
      plan.unionedPaths.push(p);
      continue;
    }
    plan.conflicts.push(p);
  }
  return plan;
}
function tryAppendUnion(base, ours, theirs, cwd) {
  if (!base || !ours || !theirs) {
    return null;
  }
  const baseLen = blobSize(base.sha, cwd);
  const oursLen = blobSize(ours.sha, cwd);
  const theirsLen = blobSize(theirs.sha, cwd);
  if (oursLen < baseLen || theirsLen < baseLen) {
    return null;
  }
  const baseBuf = catBlob(base.sha, cwd);
  const oursBuf = catBlob(ours.sha, cwd);
  const theirsBuf = catBlob(theirs.sha, cwd);
  if (hasNul(baseBuf) || hasNul(oursBuf) || hasNul(theirsBuf)) {
    return null;
  }
  if (!isPrefix(baseBuf, oursBuf) || !isPrefix(baseBuf, theirsBuf)) {
    return null;
  }
  return Buffer.concat([theirsBuf, oursBuf.subarray(baseBuf.length)]);
}
function tryCleanMerge(base, ours, theirs, cwd) {
  if (!base || !ours || !theirs) {
    return null;
  }
  const outcome2 = mergeTips(cwd, {
    base: catBlob(base.sha, cwd),
    ours: catBlob(ours.sha, cwd),
    theirs: catBlob(theirs.sha, cwd)
  });
  if (outcome2.kind !== "clean-write") {
    return null;
  }
  return { content: outcome2.bytes, mode: theirs.mode ?? ours.mode };
}
function buildMerged(plan, args) {
  const { theirs, ours, branch, upstreamLabel, scratchIndex, cwd, label } = args;
  const edits = [];
  for (const a of plan.applyOurs) {
    edits.push({ path: a.path, entry: a.entry });
  }
  for (const un of plan.unioned) {
    edits.push({ path: un.path, mode: un.mode, bytes: un.content });
  }
  const tree = buildTree2(cwd, theirs, edits, scratchIndex);
  const message = `sd ${label}: reconcile ${branch} with ${upstreamLabel}`;
  const ct = commitTree([], tree, message, [theirs, ours], { cwd });
  if (ct.status !== 0) {
    throw new Error(`git commit-tree failed: ${ct.stderr.trim()}`);
  }
  return ct.stdout.trim();
}
function outcome(status, branch, remote, upstreamLabel, newSha, upstreamTip, pushed, worktreeUpdated, attempts, plan) {
  return {
    status,
    branch,
    remote,
    upstreamLabel,
    newSha,
    upstreamTip,
    pushed,
    worktreeUpdated,
    attempts,
    unionedPaths: plan?.unionedPaths ?? [],
    oursOnlyPaths: plan?.oursOnlyPaths ?? [],
    theirsOnlyPaths: plan?.theirsOnlyPaths ?? []
  };
}
function hasNul(b) {
  return b.includes(0);
}
function isPrefix(prefix, full) {
  return full.length >= prefix.length && full.subarray(0, prefix.length).equals(prefix);
}
function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
function backoffMs(attempt) {
  const base = Math.min(400, 10 * 2 ** Math.min(attempt, 5));
  return base + Math.floor(Math.random() * base);
}

// src/git/refs.ts
function updateRefCas(ref, newSha, expectedOld, cwd) {
  const args = ["update-ref", ref, newSha];
  if (expectedOld) {
    args.push(expectedOld);
  } else {
    args.push("");
  }
  const r = git(args, { cwd });
  if (r.status !== 0) {
    throw new Error(`update-ref CAS failed for ${ref}: ${r.stderr.trim()}`);
  }
}
function fastForwardCheckout(branch, newSha, cwd) {
  const cur = revParse(branch.startsWith("refs/") ? branch : `refs/heads/${branch}`, cwd) ?? revParse(branch, cwd);
  if (!cur) {
    throw new Error(`rev-parse ${branch} failed`);
  }
  updateRefCas(`refs/heads/${branch}`, newSha, cur, cwd);
}

// src/git/revspec.ts
function splitPathRev(raw) {
  const at = raw.indexOf("@");
  if (at < 0) {
    return { path: raw, rev: null };
  }
  return { path: raw.substring(0, at), rev: raw.substring(at + 1) || null };
}
var DATE_RE = /^\d{4}\/\d{1,2}\/\d{1,2}([T :]\d{1,2}:\d{1,2}(:\d{1,2})?)?$/;
function resolveRev(rev, repoRoot) {
  if (DATE_RE.test(rev)) {
    const gitDate = rev.replace(/\//g, "-");
    const r = git(["rev-list", "-1", `--before=${gitDate}`, "HEAD"], { cwd: repoRoot });
    return r.stdout.trim() || null;
  }
  return resolveCommit(rev, repoRoot);
}

// src/git/pal.ts
var pal = {
  objects: {
    hashObjectStdin,
    hashObjectForPath,
    hashObjectNoWrite,
    hashObjectForPathNoWrite,
    hashObjectWriteBatch,
    hashObjectWriteBatchAsync,
    catBlob,
    showBlob: showBlobBuf,
    showBlobAsync: showBlobBufAsync
  },
  refs: {
    updateRefCas,
    fastForwardCheckout,
    updateRef,
    updateRefNoDeref,
    remoteBranchesContaining,
    deleteRef,
    tagDelete,
    tagCreate,
    tagAnnotated,
    tagList
  },
  index: {
    readTree,
    updateIndexCacheinfo,
    updateIndexForceRemove,
    updateIndexForceRemovePathspec,
    updateIndexInfo,
    writeTree,
    statusPorcelain,
    statusFull: statusPorcelainV1Z,
    statusFullScoped: statusPorcelainV1ZScoped,
    stagedNames: diffCachedNamesZ,
    statusFullWithIgnored: statusPorcelainIgnoredV1Z,
    statusBranch: statusBranchV2Z,
    statusBranchStream: statusBranchV2ZStream
  },
  commit: {
    commitTree,
    lsTreeNameOnly,
    lsTreeNameOnlyZ,
    lsTreeRecursiveZ,
    lsTreePath,
    lsTreeInfoZ,
    mktree: mkTree,
    show,
    logFormat,
    revListParents,
    catFileType
  },
  worktree: {
    checkout,
    checkoutDetach,
    checkoutPath,
    resetHard,
    resetHardAsync,
    addDetach: worktreeAddDetach,
    addNoCheckout: worktreeAddNoCheckout,
    sparseCheckoutInitCone,
    sparseCheckoutSet,
    removeForce: worktreeRemoveForce,
    move: worktreeMove,
    prune: worktreePrune
  },
  history: {
    revParse,
    resolveCommit,
    revListCount,
    countCommits,
    isAncestor,
    firstCommit,
    lookupBlobAt,
    lookupBlobsAtBatch,
    resolveRev,
    splitPathRev,
    mergeBase,
    fileLogPickaxe,
    fileLineHistory,
    revListObjects,
    objectSizes
  },
  merge: {
    mergeFfOnly,
    rebaseOnto,
    rebaseAbort
  },
  diff: {
    nameStatusZ: diffNameStatusZ,
    nameStatusZBetween: diffNameStatusZBetween,
    noIndex: diffNoIndex,
    unmergedNames: diffUnmergedNames,
    cachedQuiet: diffCachedQuiet,
    configShowOrigin
  },
  blame: {
    porcelain: blamePorcelain,
    revPath: blameRevPath
  },
  remote: {
    originUrl,
    fetchUpstream,
    pushFf,
    pushForceWithLease
  },
  bootstrap: {
    init: initRepository,
    clone: cloneRepository,
    connect: connectRepository
  },
  repo: {
    init: initRepository,
    clone: cloneRepository,
    connect: connectRepository
  }
};

// src/git/materialize.ts
import path7 from "node:path";
function toRepoRel(repoRoot, abs) {
  return path7.relative(repoRoot, abs).split(path7.sep).join("/");
}
function resolveHaveBlob(haveRev, repoRel, repoRoot) {
  if (haveRev.toLowerCase() !== "head") {
    return haveRev;
  }
  const blobSha = lookupBlobAt("HEAD", repoRel, repoRoot);
  if (blobSha === null) {
    throw new Error(`cannot resolve have-revision "head" to a blob for ${repoRel}`);
  }
  return blobSha;
}
function worktreeForm(repoRoot, repoRel, src) {
  const sha = "blobSha" in src ? src.blobSha : hashObjectWrite(src.bytes, repoRoot);
  if ("blobSha" in src) {
    assertBlobObjectId(sha, repoRel, repoRoot);
  }
  return catFileFiltered(sha, repoRel, repoRoot);
}
function blobForm(repoRoot, repoRel, bytes) {
  return catBlob(hashObjectForPath(bytes, repoRoot, repoRel), repoRoot);
}
async function worktreeFormAsync(repoRoot, repoRel, src) {
  const sha = "blobSha" in src ? src.blobSha : hashObjectWrite(src.bytes, repoRoot);
  if ("blobSha" in src) {
    assertBlobObjectId(sha, repoRel, repoRoot);
  }
  return catFileFilteredAsync(sha, repoRel, repoRoot);
}
async function worktreeFormAsyncValidatedBlob(repoRoot, repoRel, blobSha) {
  return catFileFilteredAsync(blobSha, repoRel, repoRoot);
}
function writeWorktreeFiltered(repoRoot, repoRel, src) {
  const bytes = worktreeForm(repoRoot, repoRel, src);
  const abs = path7.join(repoRoot, ...repoRel.split("/"));
  fs.mkdirSync(path7.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, bytes);
  return bytes;
}
function writeWorktreeBytes(repoRoot, repoRel, bytes) {
  const abs = path7.join(repoRoot, ...repoRel.split("/"));
  fs.mkdirSync(path7.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, bytes);
}
function isBlobIdHex(value) {
  return /^[0-9a-f]{40}$/.test(value) || /^[0-9a-f]{64}$/.test(value);
}
function assertBlobObjectId(sha, repoRel, repoRoot) {
  if (!isBlobIdHex(sha)) {
    throw new Error(`refusing to materialize ${repoRel} from ${sha}: not a blob id`);
  }
  try {
    const obj = readLoose(mainGitDir(repoRoot), sha.toLowerCase());
    if (obj) {
      if (obj.type !== "blob") {
        throw new Error(`refusing to materialize ${repoRel} from ${sha}: object type is ${obj.type}, not blob`);
      }
      return;
    }
  } catch (err) {
    if (err instanceof Error && err.message.startsWith("refusing to materialize")) {
      throw err;
    }
  }
  const typed = pal.commit.catFileType(sha, repoRoot);
  if (typed.status !== 0) {
    throw new Error(`refusing to materialize ${repoRel} from ${sha}: not a readable git object`);
  }
  const objectType = typed.stdout.trim();
  if (objectType !== "blob") {
    throw new Error(`refusing to materialize ${repoRel} from ${sha}: object type is ${objectType}, not blob`);
  }
}

// src/chunks/reconstruct.ts
function readHeadBlob(repoRoot, repoRel) {
  const r = pal.objects.showBlob(`HEAD:${repoRel}`, repoRoot);
  return r.status === 0 ? r.stdout : null;
}
function readHeadWorktreeForm(repoRoot, repoRel) {
  const head = readHeadDirect(repoRoot);
  if (!head.sha) {
    return null;
  }
  const sha = lookupBlobAt(head.sha, repoRel, repoRoot);
  if (sha === null) {
    return null;
  }
  return worktreeForm(repoRoot, repoRel, { blobSha: sha });
}
async function readHeadBlobAsync(repoRoot, repoRel) {
  const r = await pal.objects.showBlobAsync(`HEAD:${repoRel}`, repoRoot);
  return r.status === 0 ? r.stdout : null;
}

// src/domain/types.ts
var DEFAULT_CL = "default";
var DEFAULT_STREAM = "default";
function isValidClName(name) {
  return /^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(name);
}
function looksLikeCommitSha(name) {
  return /^[0-9a-fA-F]{40}$/.test(name) || /^[0-9a-fA-F]{64}$/.test(name);
}
function isValidPendingClName(name) {
  return isValidClName(name) && !looksLikeCommitSha(name);
}

// src/chunks/lines.ts
function splitLines2(buf) {
  const lines = [];
  let start = 0;
  for (let i = 0; i < buf.length; i++) {
    if (buf[i] === 10) {
      lines.push(buf.subarray(start, i + 1));
      start = i + 1;
    }
  }
  if (start < buf.length) {
    lines.push(buf.subarray(start));
  }
  return lines;
}
function joinLines(lines) {
  return Buffer.concat(
    /* SAFETY: asserted as Buffer[]. */
    lines
  );
}

// src/chunks/ownership.ts
import crypto3 from "node:crypto";

// src/chunks/align.ts
function key(b) {
  return b.toString("latin1");
}
function alignLines(head, work) {
  const a = splitLines2(head);
  const b = splitLines2(work);
  const ops = diffTokens(a.map(key), b.map(key));
  const segs = [];
  let pendHead = [];
  let pendNew = [];
  let commonRun = [];
  const flushChange = () => {
    if (pendHead.length || pendNew.length) {
      segs.push({ kind: "change", headStart: 0, workStart: 0, headLines: pendHead, newLines: pendNew });
      pendHead = [];
      pendNew = [];
    }
  };
  const flushCommon = () => {
    if (commonRun.length) {
      segs.push({ kind: "common", headStart: 0, workStart: 0, lines: commonRun });
      commonRun = [];
    }
  };
  let i = 0;
  let j = 0;
  for (const op of ops) {
    if (op === "=") {
      flushChange();
      commonRun.push(a[i]);
      i++;
      j++;
    } else if (op === "-") {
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
  flushChange();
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

// src/chunks/materialize.ts
function materializeClBlob(regions, cl) {
  const out = [];
  for (const r of regions) {
    if (r.kind === "keep") {
      out.push(...r.lines);
    } else if (r.cl === cl) {
      out.push(...r.newLines);
    } else {
      out.push(...r.headLines);
    }
  }
  return joinLines(out);
}
function materializeExcludingClBlob(regions, cl) {
  const out = [];
  for (const r of regions) {
    if (r.kind === "keep") {
      out.push(...r.lines);
    } else if (r.cl === cl) {
      out.push(...r.headLines);
    } else {
      out.push(...r.newLines);
    }
  }
  return joinLines(out);
}

// src/chunks/ownership.ts
function chunkSignature(headLines, newLines) {
  const h = crypto3.createHash("sha1");
  h.update(Buffer.concat(
    /* SAFETY: asserted as Buffer[]. */
    headLines
  ));
  h.update(Buffer.from([0]));
  h.update(Buffer.concat(
    /* SAFETY: asserted as Buffer[]. */
    newLines
  ));
  return h.digest("hex");
}
function resolveOwners(segments, assignments, fallbackCl) {
  const changeSegs = segments.filter((s) => s.kind === "change");
  const owner = new Array(changeSegs.length);
  const used = /* @__PURE__ */ new Set();
  const unmatched = [];
  for (const a of assignments) {
    const idx = changeSegs.findIndex(
      (s, i) => !used.has(i) && s.headStart === a.headStart && s.headLines.length === a.headLines && (!a.sig || chunkSignature(s.headLines, s.newLines) === a.sig)
    );
    if (idx >= 0) {
      used.add(idx);
      owner[idx] = a.cl;
    } else {
      unmatched.push(a);
    }
  }
  for (const a of unmatched) {
    if (!a.sig) {
      continue;
    }
    const candidates = [];
    for (let i = 0; i < changeSegs.length; i++) {
      if (used.has(i)) {
        continue;
      }
      if (chunkSignature(changeSegs[i].headLines, changeSegs[i].newLines) === a.sig) {
        candidates.push(i);
      }
    }
    if (candidates.length === 1) {
      used.add(candidates[0]);
      owner[candidates[0]] = a.cl;
    }
  }
  const result = [];
  for (let i = 0; i < changeSegs.length; i++) {
    result.push(owner[i] ?? fallbackCl);
  }
  return result;
}
function resolveRegions(headBytes, workBytes, assignments, fallbackCl = DEFAULT_CL) {
  const segments = alignLines(headBytes, workBytes);
  const owners = resolveOwners(segments, assignments, fallbackCl);
  let ci = 0;
  return segments.map((s) => {
    if (s.kind === "common") {
      return { kind: "keep", lines: s.lines };
    }
    const cl = owners[ci];
    ci++;
    return { kind: "edit", cl, headLines: s.headLines, newLines: s.newLines };
  });
}
function ownedChunkRanges(headBytes, workBytes, assignments, cl, fallbackCl = DEFAULT_CL) {
  const segments = alignLines(headBytes, workBytes);
  const owners = resolveOwners(segments, assignments, fallbackCl);
  const changeSegs = segments.filter((s) => s.kind === "change");
  const out = [];
  for (let i = 0; i < changeSegs.length; i++) {
    if (owners[i] === cl && changeSegs[i].newLines.length > 0) {
      out.push({ start: changeSegs[i].workStart + 1, count: changeSegs[i].newLines.length });
    }
  }
  return out;
}
function formatOwnedRanges(ranges) {
  return ranges.map((r) => r.count <= 1 ? `${r.start}` : `${r.start}-${r.start + r.count - 1}`).join(",");
}
function chunkViews(headBytes, workBytes, assignments, fallbackCl = DEFAULT_CL) {
  const segments = alignLines(headBytes, workBytes);
  const owners = resolveOwners(segments, assignments, fallbackCl);
  const changeSegs = segments.filter((s) => s.kind === "change");
  const out = [];
  for (let i = 0; i < changeSegs.length; i++) {
    const s = changeSegs[i];
    out.push({
      index: i,
      worktreeStart: s.workStart + 1,
      worktreeLines: s.newLines.length,
      headStart: s.headStart + 1,
      headLines: s.headLines.length,
      cl: owners[i]
    });
  }
  return out;
}
function unresolvedAssignments(headBytes, workBytes, assignments) {
  const segments = alignLines(headBytes, workBytes);
  const changeSegs = segments.filter((s) => s.kind === "change");
  const used = /* @__PURE__ */ new Set();
  const unresolved = [];
  const remaining = [];
  for (const a of assignments) {
    const idx = changeSegs.findIndex(
      (s, i) => !used.has(i) && s.headStart === a.headStart && s.headLines.length === a.headLines && (!a.sig || chunkSignature(s.headLines, s.newLines) === a.sig)
    );
    if (idx >= 0) {
      used.add(idx);
    } else {
      remaining.push(a);
    }
  }
  for (const a of remaining) {
    if (!a.sig) {
      unresolved.push(a);
      continue;
    }
    const candidates = [];
    for (let i = 0; i < changeSegs.length; i++) {
      if (!used.has(i) && chunkSignature(changeSegs[i].headLines, changeSegs[i].newLines) === a.sig) {
        candidates.push(i);
      }
    }
    if (candidates.length === 1) {
      used.add(candidates[0]);
    } else {
      unresolved.push(a);
    }
  }
  return unresolved;
}
function dropAssignments(ownership, depotPath, cl) {
  if (!ownership || !ownership[depotPath]) {
    return;
  }
  const remaining = ownership[depotPath].filter((a) => a.cl !== cl);
  if (remaining.length > 0) {
    ownership[depotPath] = remaining;
  } else {
    delete ownership[depotPath];
  }
}
function dropAllAssignmentsForCl(ownership, cl) {
  if (!ownership) {
    return;
  }
  for (const depotPath of Object.keys(ownership)) {
    dropAssignments(ownership, depotPath, cl);
  }
}
function dropAllAssignmentsForCls(ownership, cls) {
  if (!ownership || cls.size === 0) {
    return;
  }
  for (const depotPath of Object.keys(ownership)) {
    const remaining = ownership[depotPath].filter((assignment) => !cls.has(assignment.cl));
    if (remaining.length > 0) {
      ownership[depotPath] = remaining;
    } else {
      delete ownership[depotPath];
    }
  }
}
function materializeWithOwnership(headBytes, workBytes, assignments, cl, fallbackCl = DEFAULT_CL) {
  return materializeClBlob(resolveRegions(headBytes, workBytes, assignments, fallbackCl), cl);
}
function materializeExcludingOwnership(headBytes, workBytes, assignments, cl, fallbackCl = DEFAULT_CL) {
  return materializeExcludingClBlob(resolveRegions(headBytes, workBytes, assignments, fallbackCl), cl);
}
function changeSegments(headBytes, workBytes) {
  return alignLines(headBytes, workBytes).filter((s) => s.kind === "change");
}

// src/workspace/locks.ts
import path8 from "node:path";
var LOCK_STALE_MS = 3e4;
var SUBMIT_LOCK_STALE_MS = 12e4;
var EXPECTED_RELEASE_CODES = /* @__PURE__ */ new Set(["ERELEASED", "ECOMPROMISED", "ENOENT"]);
function lockAcquireError(dir, cause) {
  return new SodaError({
    sdMessage: `soda: ${path8.basename(dir)} is locked by another sd operation.`,
    hint: "Another sd command holds this lock. Wait for it to finish, then retry.",
    exitCode: 2,
    code: isRuntimeString(cause.code) ? cause.code : void 0,
    cause
  });
}
function lockCompromisedError(dir, cause) {
  return new SodaError({
    sdMessage: `soda: the lock on ${path8.basename(dir)} was lost before the operation finished; its result is not trusted.`,
    hint: "A concurrent sd operation or a stalled process invalidated the lock. Re-run the command; sd detects any work that already landed.",
    exitCode: 2,
    code: "ECOMPROMISED",
    cause
  });
}
async function safeRelease(release, _dir) {
  try {
    await release();
  } catch (err) {
    const code = (
      /* SAFETY: asserted as NodeJS.ErrnoException. */
      err.code
    );
    if (isRuntimeString(code) && EXPECTED_RELEASE_CODES.has(code)) {
      return;
    }
    throw err;
  }
}
async function runGuarded(dir, release, getCompromise, fn) {
  let value;
  let fnError;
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
  return value;
}
async function withLock(dir, fn, opts = {}) {
  const { default: lockfile } = await import("./proper-lockfile-2QDEAQWX.js");
  ensureDir(dir);
  const lockTarget = path8.join(dir, ".lock");
  if (!fs.existsSync(lockTarget)) {
    fs.writeFileSync(lockTarget, "");
  }
  let compromise = null;
  const lockOptions = (
    /* SAFETY: asserted as Parameters<typeof lockfile.lock>[1]. */
    {
      retries: { retries: 50, factor: 1.2, minTimeout: 20, maxTimeout: 200 },
      stale: opts.stale ?? LOCK_STALE_MS,
      // proper-lockfile's default onCompromised rethrows from an internal update
      // timer. That throw escapes every command's try/catch and, with no
      // process-level uncaughtException handler, crashes the whole process during
      // a long-held lock (for example a multi-minute submit whose synchronous git
      // work stalls the update timer past the stale window). Capture the
      // compromise instead so runGuarded can release the lock and surface a
      // structured, retryable SodaError through the normal error funnel.
      onCompromised: (err) => {
        compromise = err;
        opts.onCompromised?.(err);
      },
      // Route lock IO through the active hostFs backend so lock files under a
      // memory-backed sandbox stay in memory. getHostFs() returns the concrete
      // backend (real node:fs in production, the in-memory overlay in e2e) rather
      // than the seam proxy, whose empty target breaks proper-lockfile's
      // non-configurable mtime-precision cache symbol.
      fs: getHostFs()
    }
  );
  let release;
  try {
    release = await lockfile.lock(lockTarget, lockOptions);
  } catch (err) {
    throw lockAcquireError(
      dir,
      /* SAFETY: asserted as NodeJS.ErrnoException. */
      err
    );
  }
  return runGuarded(dir, release, () => compromise, fn);
}
async function withIndependentHeartbeatLock(dir, fn) {
  ensureDir(dir);
  const lockTarget = path8.join(dir, ".lock");
  if (!fs.existsSync(lockTarget)) {
    fs.writeFileSync(lockTarget, "");
  }
  let lease;
  try {
    lease = await acquireIndependentLock(lockTarget, LOCK_STALE_MS);
  } catch (err) {
    throw lockAcquireError(
      dir,
      /* SAFETY: asserted as NodeJS.ErrnoException. */
      err
    );
  }
  let compromise = null;
  return runGuarded(
    dir,
    async () => {
      const outcome2 = await lease.release();
      compromise = outcome2.compromise;
      if (outcome2.releaseError) {
        throw outcome2.releaseError;
      }
    },
    () => compromise,
    fn
  );
}
async function isLockHeld(dir, staleMs = LOCK_STALE_MS) {
  const lockTarget = path8.join(dir, ".lock");
  if (!fs.existsSync(lockTarget)) {
    return false;
  }
  try {
    const { default: lockfile } = await import("./proper-lockfile-2QDEAQWX.js");
    const checkOptions = (
      /* SAFETY: asserted as Parameters<typeof lockfile.check>[1]. */
      { stale: staleMs, fs: getHostFs() }
    );
    return await lockfile.check(lockTarget, checkOptions);
  } catch {
    return false;
  }
}

// src/workspace/pending.ts
import path9 from "node:path";
var EMPTY_PENDING = {
  version: 2,
  changelists: {
    [DEFAULT_CL]: {
      description: "<created by soda; use 'sd change' to add description>",
      files: [],
      createdAt: (/* @__PURE__ */ new Date(0)).toISOString(),
      updatedAt: (/* @__PURE__ */ new Date(0)).toISOString()
    }
  }
};
var EMPTY_STATE = {
  version: 1,
  lastKnownHEAD: null,
  lastReconcileAt: null
};
function readJsonStrict(p, fallback) {
  if (!fs.existsSync(p)) {
    return fallback;
  }
  let text;
  try {
    text = fs.readFileSync(p, "utf8");
  } catch (err) {
    throw new Error(
      `workspace file ${p} could not be read: ${/* SAFETY: asserted as Error. */
      err.message}. Investigate before re-running; soda will not silently reset your pending state.`
    );
  }
  try {
    return (
      /* SAFETY: asserted as T. */
      JSON.parse(text)
    );
  } catch (err) {
    throw new Error(
      `workspace file ${p} is corrupt (${/* SAFETY: asserted as Error. */
      err.message}). Restore from backup or delete the file manually to reset; soda will not silently overwrite it.`
    );
  }
}
function readJsonLenient(p, fallback) {
  if (!fs.existsSync(p)) {
    return fallback;
  }
  try {
    return (
      /* SAFETY: asserted as T. */
      JSON.parse(fs.readFileSync(p, "utf8"))
    );
  } catch (err) {
    process.stderr.write(
      `warning: workspace cache ${p} unreadable (${/* SAFETY: asserted as Error. */
      err.message}); rebuilding.
`
    );
    return fallback;
  }
}
function writeJsonAtomic(p, value) {
  ensureDir(path9.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}
function readPending(workspaceDir, wtName) {
  const p = pendingPath(workspaceDir, wtName);
  return readJsonStrict(p, structuredClone(EMPTY_PENDING));
}
function readPendingStaleOpenedDiagnostics(pending, repoRoot) {
  const diagnostics = [];
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const file of ch.files) {
      if (file.auto === true) {
        continue;
      }
      const issue = diagnosePendingHaveRev(file.haveRev);
      if (!issue) {
        continue;
      }
      const pathRel = path9.relative(repoRoot, file.workspacePath).split(path9.sep).join("/");
      diagnostics.push({
        kind: "stale-opened",
        cl,
        depotPath: file.depotPath,
        path: pathRel,
        haveRev: file.haveRev ?? null,
        issue,
        repairHint: issue === "missing-have-rev" ? "Repair this opened record by assigning it with sd assign -c <cl> <path> or restoring a valid have-revision." : "Repair this opened record by assigning it with sd assign -c <cl> <path> or restoring a valid have-revision (head or a blob id)."
      });
    }
  }
  return diagnostics.sort((left, right) => left.cl.localeCompare(right.cl) || left.path.localeCompare(right.path));
}
function diagnosePendingHaveRev(haveRev) {
  if (haveRev === void 0 || haveRev === null || haveRev === "") {
    return "missing-have-rev";
  }
  if (haveRev === "0" || haveRev === "head" || isBlobId(haveRev)) {
    return null;
  }
  return "invalid-have-rev";
}
function isBlobId(value) {
  return /^[0-9a-f]{40}$/.test(value) || /^[0-9a-f]{64}$/.test(value);
}
function readState(workspaceDir, wtName) {
  return readJsonLenient(statePath(workspaceDir, wtName), structuredClone(EMPTY_STATE));
}
async function mutatePending(workspaceDir, wtName, fn) {
  return withLock(worktreeDir(workspaceDir, wtName), async () => {
    const cur = readPending(workspaceDir, wtName);
    const next = await fn(cur) ?? cur;
    writeJsonAtomic(pendingPath(workspaceDir, wtName), next);
    return next;
  });
}
async function mutatePendingIfChanged(workspaceDir, wtName, fn) {
  return withLock(worktreeDir(workspaceDir, wtName), async () => {
    const cur = readPending(workspaceDir, wtName);
    const changed = fn(cur);
    if (changed) {
      writeJsonAtomic(pendingPath(workspaceDir, wtName), cur);
    }
    return cur;
  });
}
async function mutateState(workspaceDir, wtName, fn) {
  return withLock(worktreeDir(workspaceDir, wtName), async () => {
    const cur = readState(workspaceDir, wtName);
    const next = fn(cur) ?? cur;
    writeJsonAtomic(statePath(workspaceDir, wtName), next);
    return next;
  });
}
function findOpenedFile(pending, workspacePath) {
  const normalized = normalizePath(workspacePath);
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const file of ch.files) {
      if (normalizePath(file.workspacePath) === normalized) {
        return { cl, file };
      }
    }
  }
  return null;
}
function fileVisibleForChangelist(pending, repoRoot, cl, file) {
  const assignments = pending.chunkOwnership?.[file.depotPath];
  if (!assignments || assignments.length === 0) {
    return true;
  }
  if (file.action !== "edit" || file.type !== "text") {
    return true;
  }
  if (!fs.existsSync(file.workspacePath)) {
    return true;
  }
  const rel = path9.relative(repoRoot, file.workspacePath).split(path9.sep).join("/");
  const headBytes = readHeadWorktreeForm(repoRoot, rel);
  if (headBytes === null || headBytes === void 0) {
    return true;
  }
  const workBytes = fs.readFileSync(file.workspacePath);
  const views = chunkViews(headBytes, workBytes, assignments, DEFAULT_CL);
  return views.some((view) => view.cl === cl);
}
function fileHasVisibleChunksForChangelist(pending, repoRoot, cl, file) {
  const assignments = pending.chunkOwnership?.[file.depotPath];
  if (!assignments || assignments.length === 0) {
    return false;
  }
  return fileVisibleForChangelist(pending, repoRoot, cl, file);
}
function normalizePath(p) {
  const canonical = p.split("\\").join("/").normalize("NFC");
  return process.platform === "win32" ? canonical.toLowerCase() : canonical;
}
function pruneEmptyNamedChangelists(pending) {
  const toDelete = Object.entries(pending.changelists).filter(([cl, ch]) => cl !== DEFAULT_CL && ch.files.length === 0).map(([cl]) => cl);
  const deleted = new Set(toDelete);
  for (const cl of toDelete) {
    delete pending.changelists[cl];
  }
  dropAllAssignmentsForCls(pending.chunkOwnership, deleted);
}
function ensureChangelist(pending, cl) {
  if (looksLikeCommitSha(cl)) {
    throw invalidPendingClName(cl);
  }
  if (!pending.changelists[cl]) {
    const now = (/* @__PURE__ */ new Date()).toISOString();
    pending.changelists[cl] = {
      description: "",
      files: [],
      createdAt: now,
      updatedAt: now
    };
  }
  return pending.changelists[cl];
}

// src/journal/paths.ts
import path10 from "node:path";
function journalDir(workspaceDir) {
  const journalRoot = path10.join(workspaceDir, "journal");
  fs.mkdirSync(journalRoot, { recursive: true });
  return journalRoot;
}

// src/config/paths.ts
import os2 from "node:os";
import path11 from "node:path";
function profileDir(homeDir = os2.homedir()) {
  if (!homeDir) {
    throw new Error("soda: cannot resolve the user profile directory.");
  }
  return path11.join(homeDir, ".sd");
}
function profileConfigPath(homeDir) {
  return path11.join(profileDir(homeDir), "config.json");
}
function profileSidequestsRegistryPath(homeDir) {
  return path11.join(profileDir(homeDir), "sidequests.json");
}
function profileSidequestsRoot(homeDir) {
  return path11.join(profileDir(homeDir), "sidequests");
}
function profileJournalDir(homeDir) {
  return journalDir(profileDir(homeDir));
}
function workspaceConfigPath(workspaceDir) {
  return path11.join(workspaceDir, "config.json");
}

// src/workspace/globalSidequests.ts
import path12 from "node:path";
var SIDEQUESTS_VERSION = 2;
function emptyRegistry() {
  return { version: SIDEQUESTS_VERSION, sidequests: {} };
}
function writeJsonAtomic2(p, value) {
  ensureDir(path12.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}
function readGlobalSidequests(homeDir) {
  const p = profileSidequestsRegistryPath(homeDir);
  if (!fs.existsSync(p)) {
    return emptyRegistry();
  }
  let parsed;
  try {
    parsed = /* SAFETY: asserted as Omit<SidequestRegistry, "version"> & { version: number }. */
    JSON.parse(fs.readFileSync(p, "utf8"));
  } catch (err) {
    throw new Error(
      `sidequest registry ${p} is corrupt (${/* SAFETY: asserted as Error. */
      err.message}). Restore from backup or delete it manually to reset; soda will not silently overwrite it.`
    );
  }
  if (parsed.version !== SIDEQUESTS_VERSION) {
    throw new Error(
      `sidequest registry ${p} is version ${parsed.version}, but this soda speaks version ${SIDEQUESTS_VERSION}. Upgrade soda; it will not silently drop sidequest bindings it cannot read.`
    );
  }
  if (!parsed.sidequests) {
    parsed.sidequests = {};
  }
  return (
    /* SAFETY: asserted as SidequestRegistry. */
    parsed
  );
}
async function mutateGlobalSidequests(homeDir, fn) {
  const dir = profileDir(homeDir);
  return withLock(dir, async () => {
    const cur = readGlobalSidequests(homeDir);
    const next = fn(cur) ?? cur;
    next.version = SIDEQUESTS_VERSION;
    writeJsonAtomic2(profileSidequestsRegistryPath(homeDir), next);
    return next;
  });
}
async function removeRepoSidequestEntries(homeDir, repoRoot) {
  const resolvedRepoRoot = path12.resolve(repoRoot);
  const removed = [];
  await mutateGlobalSidequests(homeDir, (registry) => {
    for (const [name, entry] of Object.entries(registry.sidequests ?? {})) {
      const entryRepoRoot = isRuntimeString(
        /* SAFETY: asserted as { repoRoot?: unknown }. */
        entry.repoRoot
      ) ? path12.resolve(
        /* SAFETY: asserted as { repoRoot: string }. */
        entry.repoRoot
      ) : null;
      if (entryRepoRoot === resolvedRepoRoot) {
        removed.push({
          name,
          path: isRuntimeString(
            /* SAFETY: asserted as { path?: unknown }. */
            entry.path
          ) ? (
            /* SAFETY: asserted as { path: string }. */
            entry.path
          ) : null,
          status: "removed"
        });
        delete registry.sidequests[name];
      }
    }
  });
  return removed;
}
function readLegacyRepoSidequests(workspaceDir) {
  const p = path12.join(workspaceDir, "sidequests.json");
  if (!fs.existsSync(p)) {
    return null;
  }
  let parsed;
  try {
    parsed = /* SAFETY: asserted as typeof parsed. */
    JSON.parse(fs.readFileSync(p, "utf8"));
  } catch {
    return null;
  }
  if (parsed.version !== 1 || !parsed.sidequests) {
    return null;
  }
  return parsed.sidequests;
}
function legacyRepoSidequestsPath(workspaceDir) {
  return path12.join(workspaceDir, "sidequests.json");
}

// src/sidequest/active.ts
import path13 from "node:path";
function findSidequestRegistryEntry(repoRoot, wtName, homeDir, expectedState) {
  const mainRepoRoot = path13.dirname(mainGitDir(repoRoot));
  const registry = (
    /* SAFETY: asserted as AssertionContract. */
    readGlobalSidequests(homeDir)
  );
  return Object.values(registry.sidequests ?? {}).find(
    (entry) => entry.wtName === wtName && entry.repoRoot === mainRepoRoot && (expectedState === void 0 || entry.state === expectedState)
  );
}
function activeSidequestFor(repoRoot, wtName, homeDir) {
  return findSidequestRegistryEntry(repoRoot, wtName, homeDir, "active") ?? findSidequestRegistryEntry(repoRoot, wtName, homeDir, "published");
}
async function publishActiveSidequestFor(repoRoot, wtName, homeDir) {
  const mainRepoRoot = path13.dirname(mainGitDir(repoRoot));
  let transitioned = false;
  await mutateGlobalSidequests(homeDir, (registry) => {
    const entry = Object.values(registry.sidequests ?? {}).find(
      (candidate) => candidate.wtName === wtName && candidate.repoRoot === mainRepoRoot && candidate.state === "active"
    );
    if (entry) {
      entry.state = "published";
      transitioned = true;
    }
  });
  return transitioned;
}
function remoteCommandBlockedInSidequest(entry, command) {
  if (entry.state === "published") {
    const name = entry.name ?? "<name>";
    return {
      sdMessage: `soda: sd ${command} is not available inside PR-backed sidequest ${name}.`,
      hint: `Use 'sd sync' for the bound source, 'sd status' to inspect metadata, 'sd pull <target>' for the recorded integration target, or 'sd sidequest status ${name}' / 'sd sidequest close ${name}' for lifecycle management.`
    };
  }
  return {
    sdMessage: `soda: sd ${command} is not allowed from inside an unbound local sidequest.`,
    hint: "Use 'sd push <branch>' to publish and bind the sidequest, or 'sd sidequest refresh' for the local finish workflow."
  };
}
function sidequestEntryForWorktree(repoRoot, wtName, homeDir) {
  return findSidequestRegistryEntry(repoRoot, wtName, homeDir);
}
function orphanedSidequestEntryByPath(dirPath, homeDir) {
  const resolved = path13.resolve(dirPath);
  const registry = (
    /* SAFETY: asserted as AssertionContract2. */
    readGlobalSidequests(homeDir)
  );
  return Object.values(registry.sidequests ?? {}).find(
    (entry) => entry.state === "orphaned" && isRuntimeString(entry.path) && path13.resolve(entry.path) === resolved
  );
}
function isOrphanedSidequestWorktree(repoRoot, wtName, homeDir) {
  try {
    return findSidequestRegistryEntry(repoRoot, wtName, homeDir, "orphaned") !== void 0;
  } catch {
    return false;
  }
}

// src/workspace/streams.ts
import path14 from "node:path";
var STREAMS_SCHEMA_VERSION = 4;
function createStream(name = DEFAULT_STREAM) {
  return {
    name,
    createdAt: (/* @__PURE__ */ new Date(0)).toISOString(),
    remote: void 0,
    remoteBranch: void 0,
    lastPushedTip: void 0
  };
}
function emptyStreams(wtName, ensureDefaultStream = true) {
  return {
    schemaVersion: STREAMS_SCHEMA_VERSION,
    streams: ensureDefaultStream ? { [DEFAULT_STREAM]: createStream(DEFAULT_STREAM) } : {},
    current: { [wtName ?? "main"]: DEFAULT_STREAM }
  };
}
function hasLegacyStreamsLayout(state) {
  return Object.prototype.hasOwnProperty.call(state, "bindings") || Object.prototype.hasOwnProperty.call(state, "defaultBinding") || Object.prototype.hasOwnProperty.call(state, "defaultStreamBinding") || Object.prototype.hasOwnProperty.call(state, "defaultBranch") || Object.prototype.hasOwnProperty.call(state, "defaultBranchRef") || isObjectOrNull(state.streams) && state.streams !== null && !Array.isArray(state.streams) || isObjectOrNull(state.current) && state.current !== null && !Array.isArray(state.current);
}
function detectLegacyStreamsSchema(state) {
  if (!state || !isObjectOrNull(state) || Array.isArray(state)) {
    return null;
  }
  if (isRuntimeNumber(state.schemaVersion)) {
    if (state.schemaVersion !== STREAMS_SCHEMA_VERSION) {
      return state.schemaVersion;
    }
    return Object.prototype.hasOwnProperty.call(state, "version") ? 2 : null;
  }
  if (isRuntimeNumber(state.version)) {
    return state.version === STREAMS_SCHEMA_VERSION ? null : state.version;
  }
  return hasLegacyStreamsLayout(state) ? 2 : null;
}
function inspectStreamsFile(workspaceDir) {
  const filePath = streamsPath(workspaceDir);
  if (!fs.existsSync(filePath)) {
    return { filePath, parsed: null, legacySchemaVersion: null };
  }
  const parsed = (
    /* SAFETY: asserted as LegacyStreamsState. */
    JSON.parse(fs.readFileSync(filePath, "utf8"))
  );
  return { filePath, parsed, legacySchemaVersion: detectLegacyStreamsSchema(parsed) };
}
function writeJsonAtomic3(p, value) {
  ensureDir(path14.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}
function isRecord2(value) {
  return Boolean(value) && isObjectOrNull(value) && !Array.isArray(value);
}
function asRecord(value) {
  return isRecord2(value) ? value : null;
}
function asString(value) {
  return isRuntimeString(value) ? value : null;
}
function normalizeTipHistory(value) {
  if (!Array.isArray(value)) {
    return void 0;
  }
  const entries = [];
  for (const item of value) {
    const record = asRecord(item);
    if (!record) {
      continue;
    }
    const at = asString(record.at);
    const op = asString(record.op);
    const newTip = asString(record.newTip);
    if (!at || !op || !newTip) {
      continue;
    }
    const entry = { at, op, newTip };
    const oldTip = asString(record.oldTip);
    if (oldTip !== null) {
      entry.oldTip = oldTip;
    }
    entries.push(entry);
  }
  return entries;
}
function normalizeTargetSource(value) {
  if (value === "explicit" || value === "repo-default" || value === "provider") {
    return (
      /* SAFETY: asserted as StreamPrMetadata["targetSource"]. */
      value
    );
  }
  return void 0;
}
function normalizeBranchRef(ref) {
  if (!ref) {
    return null;
  }
  const trimmed = ref.trim();
  if (!trimmed) {
    return null;
  }
  if (trimmed.startsWith("refs/heads/")) {
    return trimmed.slice("refs/heads/".length);
  }
  if (trimmed.startsWith("refs/remotes/")) {
    const rest = trimmed.slice("refs/remotes/".length);
    const slashIndex = rest.indexOf("/");
    return slashIndex >= 0 ? rest.slice(slashIndex + 1) : rest;
  }
  return trimmed;
}
function bindingStreamName(value) {
  if (isRuntimeString(value)) {
    return value;
  }
  const record = asRecord(value);
  if (!record) {
    return null;
  }
  return asString(record.stream) ?? asString(record.streamName) ?? asString(record.name);
}
function normalizeStringRecord(value) {
  const result = {};
  const record = asRecord(value);
  if (!record) {
    return result;
  }
  for (const [key2, entry] of Object.entries(record)) {
    const streamName = bindingStreamName(entry);
    if (streamName) {
      result[key2] = streamName;
    }
  }
  return result;
}
function normalizePrMetadata(value) {
  const record = asRecord(value);
  if (!record) {
    return void 0;
  }
  const targetSource = Object.prototype.hasOwnProperty.call(record, "targetSource") ? normalizeTargetSource(record.targetSource) : void 0;
  const pr = {
    provider: asString(record.provider) ?? void 0,
    id: asString(record.id) ?? void 0,
    url: asString(record.url) ?? void 0,
    targetRef: asString(record.targetRef) ?? void 0,
    targetSource,
    sourceRef: asString(record.sourceRef) ?? void 0,
    baseTip: asString(record.baseTip) ?? void 0,
    lastSeenRemoteTip: asString(record.lastSeenRemoteTip) ?? void 0,
    status: asString(record.status) ?? void 0,
    completionStrategy: asString(record.completionStrategy) ?? void 0,
    boundAt: asString(record.boundAt) ?? void 0,
    updatedAt: asString(record.updatedAt) ?? void 0
  };
  return Object.values(pr).some((field) => field !== void 0) ? pr : void 0;
}
function normalizeStream(name, value) {
  const empty = {};
  const record = asRecord(value) ?? empty;
  const pr = normalizePrMetadata(record.pr);
  const stream = {
    name,
    createdAt: asString(record.createdAt) ?? (/* @__PURE__ */ new Date(0)).toISOString(),
    tip: asString(record.tip) ?? void 0,
    tipHistory: normalizeTipHistory(record.tipHistory),
    remote: asString(record.remote) ?? void 0,
    remoteBranch: asString(record.remoteBranch) ?? void 0,
    lastPushedTip: asString(record.lastPushedTip) ?? void 0
  };
  if (pr) {
    stream.pr = pr;
  }
  return stream;
}
function collectCurrentPointers(parsed) {
  const direct = normalizeStringRecord(parsed.current);
  if (Object.keys(direct).length > 0) {
    return direct;
  }
  return normalizeStringRecord(parsed.bindings);
}
function deriveDefaultBranch(parsed, options) {
  const directBranch = asString(parsed.defaultBranch) ?? asString(parsed.defaultBranchRef) ?? asString(asRecord(parsed.defaultBinding)?.branch) ?? asString(asRecord(parsed.defaultBinding)?.branchRef) ?? asString(asRecord(parsed.defaultStreamBinding)?.branch) ?? asString(asRecord(parsed.defaultStreamBinding)?.branchRef);
  if (directBranch) {
    return normalizeBranchRef(directBranch) ?? void 0;
  }
  const bindings = asRecord(parsed.bindings);
  if (bindings) {
    const defaultBinding = asRecord(bindings.default) ?? asRecord(bindings[DEFAULT_STREAM]);
    const branchFromBinding = asString(defaultBinding?.branch) ?? asString(defaultBinding?.branchRef) ?? asString(defaultBinding?.ref);
    if (branchFromBinding) {
      return normalizeBranchRef(branchFromBinding) ?? void 0;
    }
  }
  const headRef = options.headRef ?? (options.repoRoot ? readHeadDirect(options.repoRoot).ref : null) ?? options.upstreamRef;
  if (headRef) {
    return normalizeBranchRef(headRef) ?? void 0;
  }
  return void 0;
}
function migrateLegacyStreamsState(parsed, options) {
  const state = {
    schemaVersion: STREAMS_SCHEMA_VERSION,
    streams: {},
    current: {}
  };
  const parsedStreams = asRecord(parsed.streams);
  if (parsedStreams) {
    for (const [name, value] of Object.entries(parsedStreams)) {
      state.streams[name] = normalizeStream(name, value);
    }
  }
  if (!state.streams[DEFAULT_STREAM]) {
    state.streams[DEFAULT_STREAM] = createStream(DEFAULT_STREAM);
  }
  const current = collectCurrentPointers(parsed);
  state.current = current;
  if (options.wtName && state.current[options.wtName] === void 0) {
    state.current[options.wtName] = DEFAULT_STREAM;
  }
  const defaultBranch = deriveDefaultBranch(parsed, options);
  if (defaultBranch) {
    state.defaultBranch = defaultBranch;
  }
  return state;
}
function repairStreamsStateInternal(state, options) {
  state.schemaVersion = STREAMS_SCHEMA_VERSION;
  state.streams = state.streams ?? {};
  state.current = state.current ?? {};
  for (const stream of Object.values(state.streams)) {
    const pr = normalizePrMetadata(stream.pr);
    if (pr) {
      stream.pr = pr;
    } else {
      delete stream.pr;
    }
  }
  if (options.ensureDefaultStream ?? true) {
    if (!state.streams[DEFAULT_STREAM]) {
      state.streams[DEFAULT_STREAM] = createStream(DEFAULT_STREAM);
    }
  }
  if (options.repairCurrent && options.wtName && state.current[options.wtName] === void 0) {
    state.current[options.wtName] = DEFAULT_STREAM;
  }
  if (!state.defaultBranch) {
    const defaultBranch = deriveDefaultBranch(
      /* SAFETY: asserted as LegacyStreamsState. */
      state,
      options
    );
    if (defaultBranch) {
      state.defaultBranch = defaultBranch;
    }
  }
  return state;
}
function repairStreamsState(state, options = {}) {
  return repairStreamsStateInternal(state, options);
}
function readStreams(workspaceDir, options = {}) {
  const ensureDefaultStream = options.ensureDefaultStream ?? true;
  const migrate = options.migrate ?? false;
  const p = streamsPath(workspaceDir);
  if (!fs.existsSync(p)) {
    return repairStreamsState(emptyStreams(options.wtName, ensureDefaultStream), {
      wtName: options.wtName,
      ensureDefaultStream,
      repairCurrent: false
    });
  }
  let parsed;
  try {
    parsed = /* SAFETY: asserted as LegacyStreamsState. */
    JSON.parse(fs.readFileSync(p, "utf8"));
  } catch (err) {
    throw new Error(
      `workspace file ${p} is corrupt (${/* SAFETY: asserted as Error. */
      err.message}). Restore from backup or delete it manually to reset; soda will not silently overwrite it.`
    );
  }
  const loadedSchemaVersion = detectLegacyStreamsSchema(parsed);
  if (loadedSchemaVersion === null) {
    const state = repairStreamsState(
      /* SAFETY: asserted as StreamsState. */
      parsed,
      {
        wtName: options.wtName,
        ensureDefaultStream,
        repairCurrent: false
      }
    );
    return state;
  }
  if (loadedSchemaVersion >= 1 && loadedSchemaVersion < STREAMS_SCHEMA_VERSION) {
    if (!migrate) {
      throw new SodaError({
        sdMessage: `soda: workspace streams.json uses legacy schema version ${loadedSchemaVersion}.`,
        hint: "Run `sd doctor fix` to migrate the stream store before running other commands."
      });
    }
    const next = migrateLegacyStreamsState(parsed, {
      wtName: options.wtName,
      ensureDefaultStream,
      repairCurrent: true
    });
    repairStreamsStateInternal(next, {
      wtName: options.wtName,
      ensureDefaultStream,
      repairCurrent: true
    });
    if (migrate) {
      writeJsonAtomic3(p, next);
    }
    return next;
  }
  throw new SodaError({
    sdMessage: `soda: workspace streams.json is schema version ${loadedSchemaVersion ?? "unknown"}, but this soda speaks version ${STREAMS_SCHEMA_VERSION}.`,
    hint: "Upgrade soda; it will not silently drop stream bindings it cannot read."
  });
}
function currentStream(state, wtName) {
  const streamName = state.current[wtName];
  if (streamName === void 0) {
    throw new Error(
      `workspace stream current binding for worktree ${wtName} is missing; schema ${state.schemaVersion} requires an explicit current entry`
    );
  }
  return streamName;
}
async function mutateStreams(workspaceDir, fn) {
  return withLock(workspaceDir, async () => {
    const cur = readStreams(workspaceDir);
    const next = fn(cur) ?? cur;
    next.schemaVersion = STREAMS_SCHEMA_VERSION;
    writeJsonAtomic3(streamsPath(workspaceDir), next);
    return next;
  });
}
function reviewRef(name) {
  if (!name) {
    return void 0;
  }
  return name.startsWith("refs/") ? name : `refs/heads/${name}`;
}
function updateStreamPrBinding(stream, sourceBranch, defaultBranch, observedRemoteTip, explicitTarget) {
  const now = (/* @__PURE__ */ new Date()).toISOString();
  const existingTargetRef = stream.pr?.targetRef;
  const targetRef = explicitTarget === void 0 ? existingTargetRef ?? reviewRef(defaultBranch ?? "main") : reviewRef(explicitTarget);
  const targetSource = explicitTarget === void 0 ? existingTargetRef === void 0 ? "repo-default" : stream.pr?.targetSource : "explicit";
  stream.pr = {
    ...stream.pr,
    sourceRef: reviewRef(sourceBranch),
    targetRef,
    targetSource,
    lastSeenRemoteTip: observedRemoteTip ?? stream.pr?.lastSeenRemoteTip,
    boundAt: stream.pr?.boundAt ?? now,
    updatedAt: now
  };
}
function recordTipHistory(stream, op, newTip, oldTip = stream.tip) {
  const history = stream.tipHistory ?? [];
  history.push({ at: (/* @__PURE__ */ new Date()).toISOString(), op, oldTip: oldTip ?? null, newTip });
  stream.tipHistory = history.slice(-25);
}

// src/workspace/persistentStores.ts
import path17 from "node:path";

// src/vdiff/profile.ts
import path15 from "node:path";
function vdiffBrowserProfileDir(homeDir) {
  return path15.join(profileDir(homeDir), "vdiff", "browser-profile");
}
function ensureVdiffBrowserProfileDir(homeDir) {
  const dir = vdiffBrowserProfileDir(homeDir);
  fs.mkdirSync(dir, { recursive: true });
  return dir;
}
function recreateVdiffBrowserProfile(dir) {
  fs.mkdirSync(dir, { recursive: true });
  if (fs.existsSync(path15.join(dir, ".active"))) {
    return;
  }
  try {
    fs.rmSync(dir, { recursive: true, force: true });
  } catch {
  }
  fs.mkdirSync(dir, { recursive: true });
}

// src/workspace/schemaRegistry.ts
import path16 from "node:path";
function normalizeComparablePath(p) {
  const resolved = path16.resolve(p);
  return process.platform === "win32" ? resolved.toLowerCase() : resolved;
}
function parseJsonFile(filePath) {
  try {
    return { ok: true, value: (
      /* SAFETY: asserted as unknown. */
      JSON.parse(fs.readFileSync(filePath, "utf8"))
    ) };
  } catch (err) {
    return {
      ok: false,
      detail: `persistent state ${filePath} is unreadable (${/* SAFETY: asserted as Error. */
      err.message}). Restore it from backup or repair it before continuing.`
    };
  }
}
function numericVersion(raw) {
  return isRuntimeNumber(raw) && Number.isFinite(raw) ? raw : null;
}
function isRecord3(value) {
  return Boolean(value) && isObjectOrNull(value) && !Array.isArray(value);
}
function inspectVersionedJsonFile(opts) {
  if (!fs.existsSync(opts.filePath)) {
    return {
      storeId: opts.storeId,
      status: "absent",
      path: opts.filePath,
      detectedVersion: null,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: `${opts.title} is absent.`
    };
  }
  const parsed = parseJsonFile(opts.filePath);
  if (!parsed.ok) {
    return {
      storeId: opts.storeId,
      status: "unreadable",
      path: opts.filePath,
      detectedVersion: null,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: parsed.detail
    };
  }
  if (!isRecord3(parsed.value)) {
    return {
      storeId: opts.storeId,
      status: opts.missingFieldStatus ?? "unreadable",
      path: opts.filePath,
      detectedVersion: null,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: `${opts.title} at ${opts.filePath} must contain a JSON object with ${opts.schemaField}.`
    };
  }
  const version = numericVersion(parsed.value[opts.schemaField]);
  if (version === null) {
    const status = opts.missingFieldStatus ?? "legacy";
    return {
      storeId: opts.storeId,
      status,
      path: opts.filePath,
      detectedVersion: null,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: `${opts.title} at ${opts.filePath} is missing ${opts.schemaField}.`
    };
  }
  if (version > opts.currentVersion) {
    return {
      storeId: opts.storeId,
      status: "future",
      path: opts.filePath,
      detectedVersion: version,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: `${opts.title} at ${opts.filePath} is schema version ${version}, but this soda speaks version ${opts.currentVersion}.`
    };
  }
  const minReadable = opts.minReadableVersion ?? opts.currentVersion;
  if (version < minReadable || version < opts.currentVersion) {
    return {
      storeId: opts.storeId,
      status: "legacy",
      path: opts.filePath,
      detectedVersion: version,
      currentVersion: opts.currentVersion,
      schemaField: opts.schemaField,
      detail: `${opts.title} at ${opts.filePath} uses legacy schema version ${version}.`
    };
  }
  return {
    storeId: opts.storeId,
    status: "current",
    path: opts.filePath,
    detectedVersion: version,
    currentVersion: opts.currentVersion,
    schemaField: opts.schemaField,
    detail: `${opts.title} at ${opts.filePath} is schema version ${version}.`
  };
}
function inspectOpaqueStore(storeId, title, storePath) {
  return {
    storeId,
    status: fs.existsSync(storePath) ? "unversioned" : "absent",
    path: storePath,
    detectedVersion: null,
    currentVersion: null,
    schemaField: null,
    detail: fs.existsSync(storePath) ? `${title} exists at ${storePath}.` : `${title} is absent.`
  };
}
function matchPersistentStorePath(descriptor, candidatePath, ctx) {
  if (!candidatePath) {
    return false;
  }
  if (descriptor.ownsPath) {
    return descriptor.ownsPath(candidatePath, ctx);
  }
  const normalizedCandidate = normalizeComparablePath(candidatePath);
  const resolved = descriptor.resolvePaths(ctx).map((entry) => entry && normalizeComparablePath(entry)).filter((entry) => Boolean(entry));
  if (descriptor.matchMode === "exact") {
    return resolved.some((entry) => entry === normalizedCandidate);
  }
  if (descriptor.matchMode === "prefix") {
    return resolved.some((entry) => normalizedCandidate === entry || normalizedCandidate.startsWith(`${entry}${path16.sep}`));
  }
  return false;
}
function findPersistentStoreForPath(descriptors, candidatePath, ctx) {
  let best = null;
  for (const descriptor of descriptors) {
    if (!matchPersistentStorePath(descriptor, candidatePath, ctx)) {
      continue;
    }
    const specificity = descriptor.resolvePaths(ctx).map((entry) => entry.length).reduce((max, length) => length > max ? length : max, 0);
    if (!best || specificity > best.specificity) {
      best = { descriptor, specificity };
    }
  }
  return best?.descriptor ?? null;
}
function assertCurrentPersistentStore(descriptor, ctx) {
  const inspection = descriptor.inspect(ctx);
  if (descriptor.readPolicy !== "doctor-fix" && descriptor.readPolicy !== "current-only") {
    return inspection;
  }
  if (inspection.status === "absent" || inspection.status === "current" || inspection.status === "unversioned") {
    return inspection;
  }
  if (inspection.status === "legacy" || inspection.status === "mixed") {
    const hint = descriptor.doctorAction === "migrate" ? `Run \`sd doctor fix\` to migrate ${descriptor.title.toLowerCase()} before running other commands.` : descriptor.doctorAction === "repair" ? `Run \`sd doctor fix\` to repair ${descriptor.title.toLowerCase()} before running other commands.` : `Repair or recreate ${descriptor.title.toLowerCase()} before running other commands.`;
    throw new SodaError({
      sdMessage: `soda: ${descriptor.title} uses legacy schema state${inspection.detectedVersion === null ? "" : ` version ${inspection.detectedVersion}`}.`,
      hint
    });
  }
  if (inspection.status === "future") {
    throw new SodaError({
      sdMessage: inspection.detail,
      hint: "Upgrade soda; it will not silently misread newer persistent state."
    });
  }
  throw new SodaError({ sdMessage: inspection.detail });
}

// src/workspace/persistentStores.ts
var STREAMS_SCHEMA_VERSION2 = 4;
var CONFLICTS_VERSION = 3;
var RESOLUTION_CACHE_VERSION = 2;
var PENDING_VERSION = 2;
var STATE_VERSION = 1;
var SIDEQUESTS_VERSION2 = 2;
var MERGE_TRANSACTION_VERSION = 2;
var CARRY_JOURNAL_VERSION = 1;
var PERF_TOGGLE_VERSION = 1;
var UNDO_HISTORY_VERSION = 1;
function firstPath(paths) {
  return paths[0] ?? null;
}
function discoverRegisteredTempResidue(ctx) {
  const residues = /* @__PURE__ */ new Map();
  const parentGroups = /* @__PURE__ */ new Map();
  for (const descriptor of persistentStoreDescriptors) {
    if (descriptor.classification !== "ephemeral" || descriptor.doctorAction === "none") {
      continue;
    }
    if (descriptor.matchMode !== "custom") {
      continue;
    }
    const ownsPath = descriptor.ownsPath;
    if (!ownsPath) {
      continue;
    }
    const representativePaths = descriptor.resolvePaths(ctx);
    const representativePath = firstPath(representativePaths);
    if (!representativePath) {
      continue;
    }
    const parentDir = path17.dirname(representativePath);
    if (!fs.existsSync(parentDir)) {
      continue;
    }
    const normalizedParentDir = normalizeComparablePath2(parentDir);
    const existingGroup = parentGroups.get(normalizedParentDir);
    const groupedDescriptor = {
      descriptor,
      ownsPath
    };
    if (existingGroup) {
      existingGroup.descriptors.push(groupedDescriptor);
    } else {
      parentGroups.set(normalizedParentDir, { parentDir, descriptors: [groupedDescriptor] });
    }
  }
  for (const { parentDir, descriptors } of parentGroups.values()) {
    const entries = fs.readdirSync(parentDir, { withFileTypes: true });
    for (const entry of entries) {
      if (!entry.isFile()) {
        continue;
      }
      const candidatePath = path17.join(parentDir, entry.name);
      for (const groupedDescriptor of descriptors) {
        if (!groupedDescriptor.ownsPath(candidatePath, ctx)) {
          continue;
        }
        const normalizedPath = normalizeComparablePath2(candidatePath);
        if (!residues.has(normalizedPath)) {
          residues.set(normalizedPath, { path: candidatePath, descriptorId: groupedDescriptor.descriptor.id });
        }
      }
    }
  }
  return Array.from(residues.values());
}
function workspaceRepoIdPath(workspaceDir) {
  return path17.join(workspaceDir, "repo-id");
}
function workspaceJournalDir(workspaceDir) {
  return path17.join(workspaceDir, "journal");
}
function workspaceUndoHistoryPath(workspaceDir) {
  return path17.join(workspaceDir, "journal", "undo", "history.json");
}
function workspaceUndoSnapshotsRoot(workspaceDir) {
  return path17.join(workspaceDir, "journal", "undo", "snapshots");
}
function workspacePerfReportsDir(workspaceDir) {
  return path17.join(workspaceDir, "perf");
}
function profilePerfReportsDir(homeDir) {
  return path17.join(profileDir(homeDir), "perf");
}
function workspaceVdiffDir(workspaceDir) {
  return path17.join(workspaceDir, "vdiff");
}
function workspaceGitInfoExcludePath(repoRoot) {
  return path17.join(repoRoot, ".git", "info", "exclude");
}
function profileJournalDir2(homeDir) {
  return path17.join(profileDir(homeDir), "journal");
}
function normalizeComparablePath2(filePath) {
  const resolved = path17.resolve(filePath);
  return process.platform === "win32" ? resolved.toLowerCase() : resolved;
}
function ownsExactPath(candidatePath, expectedPath) {
  return normalizeComparablePath2(candidatePath) === normalizeComparablePath2(expectedPath);
}
function ownsAtomicTempFile(candidatePath, storePath) {
  const expectedDir = normalizeComparablePath2(path17.dirname(storePath));
  if (normalizeComparablePath2(path17.dirname(candidatePath)) !== expectedDir) {
    return false;
  }
  const basename = path17.basename(storePath);
  const escapedBasename = basename.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return new RegExp(`^${escapedBasename}\\.tmp\\.\\d+\\.\\d+$`).test(path17.basename(candidatePath));
}
function ownsShelfTempArchive(candidatePath, shelvesDir) {
  const expectedDir = normalizeComparablePath2(shelvesDir);
  if (normalizeComparablePath2(path17.dirname(candidatePath)) !== expectedDir) {
    return false;
  }
  return /^[^/\\]+\.dpk\..+\.(tmp|bak)$/.test(path17.basename(candidatePath));
}
function customOpaqueDescriptor(args) {
  return opaqueDescriptor({
    id: args.id,
    title: args.title,
    scope: args.scope,
    pathKind: args.pathKind,
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: args.classification ?? "ephemeral",
    readPolicy: "opaque",
    lockDomain: args.lockDomain,
    doctorAction: args.doctorAction ?? "manual",
    resolvePaths: args.resolvePaths,
    ownsPath: args.ownsPath
  });
}
function externalArtifactInspection(id, detail) {
  return {
    storeId: id,
    status: "absent",
    path: null,
    detectedVersion: null,
    currentVersion: null,
    schemaField: null,
    detail
  };
}
function unresolvedInspection(descriptor) {
  return {
    storeId: descriptor.id,
    status: "absent",
    path: null,
    detectedVersion: null,
    currentVersion: descriptor.currentVersion,
    schemaField: descriptor.schemaField,
    detail: `${descriptor.title} is not addressable in this context.`
  };
}
function readJson(filePath) {
  return JSON.parse(fs.readFileSync(filePath, "utf8"));
}
function isRecord4(value) {
  return Boolean(value) && isObjectOrNull(value) && !Array.isArray(value);
}
function versionedJsonDescriptor(descriptor) {
  return {
    ...descriptor,
    inspect(ctx) {
      const storePath = firstPath(descriptor.resolvePaths(ctx));
      if (!storePath) {
        return unresolvedInspection(descriptor);
      }
      return inspectVersionedJsonFile({
        storeId: descriptor.id,
        title: descriptor.title,
        filePath: storePath,
        schemaField: descriptor.schemaField ?? "version",
        currentVersion: descriptor.currentVersion ?? 0,
        minReadableVersion: descriptor.minReadableVersion ?? descriptor.currentVersion ?? 0,
        missingFieldStatus: descriptor.readPolicy === "doctor-fix" ? "legacy" : "unreadable"
      });
    }
  };
}
function opaqueDescriptor(descriptor) {
  return {
    ...descriptor,
    inspect(ctx) {
      const storePath = firstPath(descriptor.resolvePaths(ctx));
      if (!storePath) {
        return unresolvedInspection(descriptor);
      }
      return inspectOpaqueStore(descriptor.id, descriptor.title, storePath);
    }
  };
}
function migrateStreamsStore(ctx) {
  if (!ctx.workspaceDir || !ctx.wtName) {
    return { changed: false, detail: "streams store is not addressable in this context.", path: null };
  }
  const filePath = streamsPath(ctx.workspaceDir);
  const before = inspectStreamsStore(ctx);
  if (before.status === "absent" || before.status === "current") {
    return { changed: false, detail: before.detail, path: filePath };
  }
  readStreams(ctx.workspaceDir, { wtName: ctx.wtName, ensureDefaultStream: true, migrate: true });
  return { changed: true, detail: `migrated streams store to schema version ${STREAMS_SCHEMA_VERSION2}.`, path: filePath };
}
function migrateConflicts(ctx) {
  if (!ctx.workspaceDir || !ctx.wtName) {
    return { changed: false, detail: "conflicts store is not addressable in this context.", path: null };
  }
  const filePath = conflictsPath(ctx.workspaceDir, ctx.wtName);
  if (!fs.existsSync(filePath)) {
    return { changed: false, detail: "conflicts store is absent.", path: filePath };
  }
  const parsed = readJson(filePath);
  if (!isRecord4(parsed) || !Array.isArray(parsed.conflicts)) {
    throw new Error(`workspace conflicts store ${filePath} is unreadable and cannot be migrated automatically.`);
  }
  writeJsonAtomic(filePath, { version: CONFLICTS_VERSION, conflicts: parsed.conflicts });
  return { changed: true, detail: `migrated conflicts store to version ${CONFLICTS_VERSION}.`, path: filePath };
}
function namespaceResolutionEntries(entries) {
  const next = {};
  for (const [key2, value] of Object.entries(entries)) {
    const normalizedKey = key2.startsWith("file:") || key2.startsWith("chunk:") ? key2 : `file:${key2}`;
    next[normalizedKey] = value;
  }
  return next;
}
function migrateResolutionCache(ctx) {
  if (!ctx.workspaceDir) {
    return { changed: false, detail: "resolution cache is not addressable in this context.", path: null };
  }
  const filePath = resolutionCachePath(ctx.workspaceDir);
  if (!fs.existsSync(filePath)) {
    return { changed: false, detail: "resolution cache is absent.", path: filePath };
  }
  const parsed = readJson(filePath);
  if (!isRecord4(parsed) || !isRecord4(parsed.entries)) {
    throw new Error(`workspace resolution cache ${filePath} is unreadable and cannot be migrated automatically.`);
  }
  writeJsonAtomic(filePath, {
    version: RESOLUTION_CACHE_VERSION,
    entries: namespaceResolutionEntries(parsed.entries)
  });
  return { changed: true, detail: `migrated resolution cache to version ${RESOLUTION_CACHE_VERSION}.`, path: filePath };
}
function migratePending(ctx) {
  if (!ctx.workspaceDir || !ctx.wtName) {
    return { changed: false, detail: "pending changelists are not addressable in this context.", path: null };
  }
  const filePath = pendingPath(ctx.workspaceDir, ctx.wtName);
  if (!fs.existsSync(filePath)) {
    return { changed: false, detail: "pending changelists are absent.", path: filePath };
  }
  const parsed = readJson(filePath);
  if (!isRecord4(parsed) || !isRecord4(parsed.changelists)) {
    throw new Error(`pending changelists store ${filePath} is unreadable and cannot be migrated automatically.`);
  }
  const version = isRuntimeNumber(parsed.version) && Number.isFinite(parsed.version) ? parsed.version : null;
  if (version === PENDING_VERSION) {
    return { changed: false, detail: `pending changelists are already version ${PENDING_VERSION}.`, path: filePath };
  }
  if (version !== 1) {
    throw new Error(`pending changelists store ${filePath} has unsupported schema version ${version === null ? "unknown" : version}.`);
  }
  writeJsonAtomic(filePath, {
    version: PENDING_VERSION,
    changelists: parsed.changelists,
    chunkOwnership: isRecord4(parsed.chunkOwnership) ? parsed.chunkOwnership : {}
  });
  return { changed: true, detail: `migrated pending changelists to version ${PENDING_VERSION}.`, path: filePath };
}
function inspectStreamsStore(ctx) {
  if (!ctx.workspaceDir) {
    return {
      storeId: "workspace-streams",
      status: "absent",
      path: null,
      detectedVersion: null,
      currentVersion: STREAMS_SCHEMA_VERSION2,
      schemaField: "schemaVersion",
      detail: "workspace streams are not addressable in this context."
    };
  }
  const descriptor = persistentStoreDescriptor("workspace-streams");
  const filePath = streamsPath(ctx.workspaceDir);
  const info = inspectStreamsFile(ctx.workspaceDir);
  if (info.parsed === null) {
    return {
      storeId: descriptor.id,
      status: "absent",
      path: filePath,
      detectedVersion: null,
      currentVersion: STREAMS_SCHEMA_VERSION2,
      schemaField: descriptor.schemaField,
      detail: "workspace streams store is absent."
    };
  }
  if (info.legacySchemaVersion === null) {
    return {
      storeId: descriptor.id,
      status: "current",
      path: filePath,
      detectedVersion: STREAMS_SCHEMA_VERSION2,
      currentVersion: STREAMS_SCHEMA_VERSION2,
      schemaField: descriptor.schemaField,
      detail: `workspace streams store is schema version ${STREAMS_SCHEMA_VERSION2}.`
    };
  }
  const record = info.parsed;
  const hasVersion = Object.prototype.hasOwnProperty.call(record, "version");
  const hasSchemaVersion = Object.prototype.hasOwnProperty.call(record, "schemaVersion");
  if (info.legacySchemaVersion > STREAMS_SCHEMA_VERSION2) {
    return {
      storeId: descriptor.id,
      status: "future",
      path: filePath,
      detectedVersion: info.legacySchemaVersion,
      currentVersion: STREAMS_SCHEMA_VERSION2,
      schemaField: descriptor.schemaField,
      detail: `workspace streams store is schema version ${info.legacySchemaVersion}, but this soda speaks version ${STREAMS_SCHEMA_VERSION2}.`
    };
  }
  return {
    storeId: descriptor.id,
    status: hasVersion && hasSchemaVersion ? "mixed" : "legacy",
    path: filePath,
    detectedVersion: info.legacySchemaVersion,
    currentVersion: STREAMS_SCHEMA_VERSION2,
    schemaField: descriptor.schemaField,
    detail: hasVersion && hasSchemaVersion ? `workspace streams store mixes legacy and current schema markers at ${filePath}.` : `workspace streams store uses legacy schema version ${info.legacySchemaVersion}.`
  };
}
var persistentStoreDescriptors = [
  versionedJsonDescriptor({
    id: "profile-config",
    title: "profile config",
    scope: "profile",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: CONFIG_VERSION,
    minReadableVersion: CONFIG_VERSION,
    minWritableVersion: CONFIG_VERSION,
    criticality: "important",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "profile",
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.homeDir ? [profileConfigPath(ctx.homeDir)] : []
  }),
  versionedJsonDescriptor({
    id: "profile-sidequests-registry",
    title: "global sidequest registry",
    scope: "profile",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: SIDEQUESTS_VERSION2,
    minReadableVersion: SIDEQUESTS_VERSION2,
    minWritableVersion: SIDEQUESTS_VERSION2,
    criticality: "critical",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "profile",
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.homeDir ? [profileSidequestsRegistryPath(ctx.homeDir)] : []
  }),
  opaqueDescriptor({
    id: "profile-sidequest-root",
    title: "profile sidequest root",
    scope: "profile",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "ephemeral",
    readPolicy: "opaque",
    lockDomain: "profile",
    doctorAction: "repair",
    resolvePaths: (ctx) => ctx.homeDir ? [profileSidequestsRoot(ctx.homeDir)] : []
  }),
  opaqueDescriptor({
    id: "profile-journal",
    title: "profile journal",
    scope: "profile",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "append-only-log",
    readPolicy: "opaque",
    lockDomain: "profile",
    doctorAction: "repair",
    resolvePaths: (ctx) => ctx.homeDir ? [profileJournalDir2(ctx.homeDir)] : []
  }),
  opaqueDescriptor({
    id: "profile-perf-reports",
    title: "profile perf reports",
    scope: "profile",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "profile",
    doctorAction: "prune",
    resolvePaths: (ctx) => ctx.homeDir ? [profilePerfReportsDir(ctx.homeDir)] : []
  }),
  opaqueDescriptor({
    id: "profile-vdiff-browser-profile",
    title: "vdiff browser profile",
    scope: "profile",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "profile",
    doctorAction: "repair",
    resolvePaths: (ctx) => ctx.homeDir ? [vdiffBrowserProfileDir(ctx.homeDir)] : []
  }),
  customOpaqueDescriptor({
    id: "profile-root-lock",
    title: "profile root lock",
    scope: "profile",
    pathKind: "plain-file",
    lockDomain: "profile",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.homeDir ? [path17.join(profileDir(ctx.homeDir), ".lock")] : [],
    ownsPath: (candidatePath, ctx) => ctx.homeDir ? ownsExactPath(candidatePath, path17.join(profileDir(ctx.homeDir), ".lock")) : false
  }),
  customOpaqueDescriptor({
    id: "profile-root-lock-manager",
    title: "profile root lock manager",
    scope: "profile",
    pathKind: "plain-file",
    lockDomain: "profile",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.homeDir ? [path17.join(profileDir(ctx.homeDir), ".lock.lock")] : [],
    ownsPath: (candidatePath, ctx) => ctx.homeDir ? ownsExactPath(candidatePath, path17.join(profileDir(ctx.homeDir), ".lock.lock")) : false
  }),
  customOpaqueDescriptor({
    id: "profile-sidequests-registry-temp",
    title: "profile sidequests registry temp",
    scope: "profile",
    pathKind: "json-file",
    lockDomain: "profile",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => ctx.homeDir ? [path17.join(path17.dirname(profileSidequestsRegistryPath(ctx.homeDir)), "sidequests.json.tmp.0.0")] : [],
    ownsPath: (candidatePath, ctx) => ctx.homeDir ? ownsAtomicTempFile(candidatePath, profileSidequestsRegistryPath(ctx.homeDir)) : false
  }),
  versionedJsonDescriptor({
    id: "workspace-config",
    title: "workspace config",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: CONFIG_VERSION,
    minReadableVersion: CONFIG_VERSION,
    minWritableVersion: CONFIG_VERSION,
    criticality: "important",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.workspaceDir ? [workspaceConfigPath(ctx.workspaceDir)] : []
  }),
  opaqueDescriptor({
    id: "workspace-meta",
    title: "repo metadata",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "important",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "repair",
    resolvePaths: (ctx) => ctx.workspaceDir ? [metaPath(ctx.workspaceDir)] : []
  }),
  opaqueDescriptor({
    id: "workspace-repo-identity",
    title: "repo identity",
    scope: "workspace",
    pathKind: "plain-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "critical",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "repair",
    resolvePaths: (ctx) => ctx.workspaceDir ? [workspaceRepoIdPath(ctx.workspaceDir)] : []
  }),
  opaqueDescriptor({
    id: "workspace-counter",
    title: "changelist counter",
    scope: "workspace",
    pathKind: "plain-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.workspaceDir ? [counterPath(ctx.workspaceDir)] : []
  }),
  {
    id: "workspace-streams",
    title: "workspace streams store",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "schemaVersion",
    currentVersion: STREAMS_SCHEMA_VERSION2,
    minReadableVersion: STREAMS_SCHEMA_VERSION2,
    minWritableVersion: STREAMS_SCHEMA_VERSION2,
    criticality: "critical",
    classification: "durable",
    readPolicy: "doctor-fix",
    lockDomain: "workspace",
    doctorAction: "migrate",
    resolvePaths: (ctx) => ctx.workspaceDir ? [streamsPath(ctx.workspaceDir)] : [],
    inspect: inspectStreamsStore,
    migrate: migrateStreamsStore
  },
  versionedJsonDescriptor({
    id: "workspace-resolution-cache",
    title: "resolution cache",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: RESOLUTION_CACHE_VERSION,
    minReadableVersion: RESOLUTION_CACHE_VERSION,
    minWritableVersion: RESOLUTION_CACHE_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "doctor-fix",
    lockDomain: "workspace",
    doctorAction: "migrate",
    resolvePaths: (ctx) => ctx.workspaceDir ? [resolutionCachePath(ctx.workspaceDir)] : [],
    migrate: migrateResolutionCache
  }),
  opaqueDescriptor({
    id: "workspace-git-hooks",
    title: "managed git hooks",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "important",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "repair",
    resolvePaths: (ctx) => ctx.workspaceDir ? [gitInterlockHooksDir(ctx.workspaceDir)] : []
  }),
  opaqueDescriptor({
    id: "workspace-git-exclude",
    title: "managed git exclude metadata",
    scope: "workspace",
    pathKind: "plain-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "git-metadata",
    doctorAction: "repair",
    resolvePaths: (ctx) => ctx.repoRoot ? [workspaceGitInfoExcludePath(ctx.repoRoot)] : []
  }),
  customOpaqueDescriptor({
    id: "workspace-root-lock",
    title: "workspace root lock",
    scope: "workspace",
    pathKind: "plain-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir ? [path17.join(ctx.workspaceDir, ".lock")] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir ? ownsExactPath(candidatePath, path17.join(ctx.workspaceDir, ".lock")) : false
  }),
  customOpaqueDescriptor({
    id: "workspace-root-lock-manager",
    title: "workspace root lock manager",
    scope: "workspace",
    pathKind: "plain-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir ? [path17.join(ctx.workspaceDir, ".lock.lock")] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir ? ownsExactPath(candidatePath, path17.join(ctx.workspaceDir, ".lock.lock")) : false
  }),
  customOpaqueDescriptor({
    id: "workspace-meta-temp",
    title: "workspace meta temp",
    scope: "workspace",
    pathKind: "json-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => ctx.workspaceDir ? [path17.join(path17.dirname(metaPath(ctx.workspaceDir)), `${path17.basename(metaPath(ctx.workspaceDir))}.tmp.0.0`)] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir ? ownsAtomicTempFile(candidatePath, metaPath(ctx.workspaceDir)) : false
  }),
  customOpaqueDescriptor({
    id: "workspace-repo-identity-temp",
    title: "workspace repo identity temp",
    scope: "workspace",
    pathKind: "plain-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => ctx.workspaceDir ? [path17.join(path17.dirname(workspaceRepoIdPath(ctx.workspaceDir)), `${path17.basename(workspaceRepoIdPath(ctx.workspaceDir))}.tmp.0.0`)] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir ? ownsAtomicTempFile(candidatePath, workspaceRepoIdPath(ctx.workspaceDir)) : false
  }),
  customOpaqueDescriptor({
    id: "workspace-streams-temp",
    title: "workspace streams temp",
    scope: "workspace",
    pathKind: "json-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => ctx.workspaceDir ? [path17.join(path17.dirname(streamsPath(ctx.workspaceDir)), "streams.json.tmp.0.0")] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir ? ownsAtomicTempFile(candidatePath, streamsPath(ctx.workspaceDir)) : false
  }),
  customOpaqueDescriptor({
    id: "workspace-shelves-lock",
    title: "workspace shelves lock",
    scope: "workspace",
    pathKind: "plain-file",
    lockDomain: "shelves",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir ? [path17.join(shelvesRoot(ctx.workspaceDir), ".lock")] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir ? ownsExactPath(candidatePath, path17.join(shelvesRoot(ctx.workspaceDir), ".lock")) : false
  }),
  customOpaqueDescriptor({
    id: "workspace-shelves-lock-manager",
    title: "workspace shelves lock manager",
    scope: "workspace",
    pathKind: "plain-file",
    lockDomain: "shelves",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir ? [path17.join(shelvesRoot(ctx.workspaceDir), ".lock.lock")] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir ? ownsExactPath(candidatePath, path17.join(shelvesRoot(ctx.workspaceDir), ".lock.lock")) : false
  }),
  customOpaqueDescriptor({
    id: "workspace-shelf-temp",
    title: "workspace shelf temp",
    scope: "workspace",
    pathKind: "archive",
    lockDomain: "shelves",
    classification: "ephemeral",
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.workspaceDir ? [path17.join(shelvesRoot(ctx.workspaceDir), "default.dpk.0.tmp")] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir ? ownsShelfTempArchive(candidatePath, shelvesRoot(ctx.workspaceDir)) : false
  }),
  opaqueDescriptor({
    id: "workspace-shelves",
    title: "shelf archives",
    scope: "workspace",
    pathKind: "archive",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "important",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "shelves",
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.workspaceDir ? [shelvesRoot(ctx.workspaceDir)] : []
  }),
  opaqueDescriptor({
    id: "workspace-journal",
    title: "repo journal",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "append-only-log",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.workspaceDir ? [workspaceJournalDir(ctx.workspaceDir)] : []
  }),
  opaqueDescriptor({
    id: "workspace-worktrees-root",
    title: "worktree state root",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir ? [worktreesRoot(ctx.workspaceDir)] : []
  }),
  opaqueDescriptor({
    id: "workspace-legacy-sidequests-marker",
    title: "retired per-repo sidequest registry",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "retired",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "repair",
    resolvePaths: (ctx) => ctx.workspaceDir ? [path17.join(ctx.workspaceDir, "sidequests.json")] : []
  }),
  versionedJsonDescriptor({
    id: "workspace-dev-perf-toggle",
    title: "perf toggle marker",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: PERF_TOGGLE_VERSION,
    minReadableVersion: PERF_TOGGLE_VERSION,
    minWritableVersion: PERF_TOGGLE_VERSION,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "best-effort",
    lockDomain: "workspace",
    doctorAction: "rebuild",
    resolvePaths: (ctx) => ctx.workspaceDir ? [perfTogglePath(ctx.workspaceDir)] : []
  }),
  opaqueDescriptor({
    id: "workspace-perf-reports",
    title: "perf reports",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "prune",
    resolvePaths: (ctx) => ctx.workspaceDir ? [workspacePerfReportsDir(ctx.workspaceDir)] : []
  }),
  opaqueDescriptor({
    id: "workspace-vdiff-server-state",
    title: "vdiff server state",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "prune",
    resolvePaths: (ctx) => ctx.workspaceDir ? [workspaceVdiffDir(ctx.workspaceDir)] : []
  }),
  {
    id: "workspace-vdiff-diagnostics",
    title: "vdiff diagnostics",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "prune",
    resolvePaths: (ctx) => ctx.repoRoot ? [ctx.repoRoot] : [],
    inspect(ctx) {
      const root = ctx.repoRoot;
      return {
        storeId: "workspace-vdiff-diagnostics",
        status: root ? "unversioned" : "absent",
        path: root ?? null,
        detectedVersion: null,
        currentVersion: null,
        schemaField: null,
        detail: root ? "vdiff diagnostics are per-session .sd-vdiff-*.json/.log files under the repo root." : "vdiff diagnostics are not addressable in this context."
      };
    },
    ownsPath(candidatePath, ctx) {
      if (!ctx.repoRoot) {
        return false;
      }
      const parent = path17.resolve(path17.dirname(candidatePath));
      const root = path17.resolve(ctx.repoRoot);
      if (process.platform === "win32" ? parent.toLowerCase() !== root.toLowerCase() : parent !== root) {
        return false;
      }
      return /^\.sd-vdiff-.*\.(json|log)$/.test(path17.basename(candidatePath));
    }
  },
  opaqueDescriptor({
    id: "workspace-review-sessions",
    title: "unified review sessions",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    // Doctor reclaims dead/malformed sessions via the review-sessions check.
    // Live review runtimes must not be bulk-pruned; dead sessions are doctor reclaim.
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.workspaceDir ? [reviewSessionsRoot(ctx.workspaceDir)] : []
  }),
  versionedJsonDescriptor({
    id: "journal-undo-history",
    title: "undo history",
    scope: "workspace",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: UNDO_HISTORY_VERSION,
    minReadableVersion: UNDO_HISTORY_VERSION,
    minWritableVersion: UNDO_HISTORY_VERSION,
    criticality: "important",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.workspaceDir ? [workspaceUndoHistoryPath(ctx.workspaceDir)] : []
  }),
  customOpaqueDescriptor({
    id: "journal-undo-history-temp",
    title: "undo history temp",
    scope: "workspace",
    pathKind: "json-file",
    lockDomain: "workspace",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => ctx.workspaceDir ? [`${workspaceUndoHistoryPath(ctx.workspaceDir)}.tmp.0.0`] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir ? ownsAtomicTempFile(candidatePath, workspaceUndoHistoryPath(ctx.workspaceDir)) : false
  }),
  opaqueDescriptor({
    id: "journal-undo-snapshots",
    title: "undo snapshots",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "important",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.workspaceDir ? [workspaceUndoSnapshotsRoot(ctx.workspaceDir)] : []
  }),
  versionedJsonDescriptor({
    id: "worktree-pending",
    title: "pending changelists",
    scope: "worktree",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: PENDING_VERSION,
    minReadableVersion: PENDING_VERSION,
    minWritableVersion: PENDING_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "doctor-fix",
    lockDomain: "worktree",
    doctorAction: "migrate",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [pendingPath(ctx.workspaceDir, ctx.wtName)] : [],
    migrate: migratePending
  }),
  versionedJsonDescriptor({
    id: "worktree-state-cache",
    title: "worktree state cache",
    scope: "worktree",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: STATE_VERSION,
    minReadableVersion: STATE_VERSION,
    minWritableVersion: STATE_VERSION,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "best-effort",
    lockDomain: "worktree",
    doctorAction: "rebuild",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [statePath(ctx.workspaceDir, ctx.wtName)] : []
  }),
  versionedJsonDescriptor({
    id: "worktree-conflicts",
    title: "worktree conflicts store",
    scope: "worktree",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: CONFLICTS_VERSION,
    minReadableVersion: CONFLICTS_VERSION,
    minWritableVersion: CONFLICTS_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "doctor-fix",
    lockDomain: "workspace",
    doctorAction: "migrate",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [conflictsPath(ctx.workspaceDir, ctx.wtName)] : [],
    migrate: migrateConflicts
  }),
  versionedJsonDescriptor({
    id: "worktree-merge-transaction",
    title: "merge transaction",
    scope: "worktree",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: MERGE_TRANSACTION_VERSION,
    minReadableVersion: MERGE_TRANSACTION_VERSION,
    minWritableVersion: MERGE_TRANSACTION_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "workspace",
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [mergeTransactionPath(ctx.workspaceDir, ctx.wtName)] : []
  }),
  versionedJsonDescriptor({
    id: "worktree-carry-journal",
    title: "carry journal",
    scope: "worktree",
    pathKind: "json-file",
    matchMode: "exact",
    schemaField: "version",
    currentVersion: CARRY_JOURNAL_VERSION,
    minReadableVersion: CARRY_JOURNAL_VERSION,
    minWritableVersion: CARRY_JOURNAL_VERSION,
    criticality: "critical",
    classification: "durable",
    readPolicy: "current-only",
    lockDomain: "carry-guard",
    doctorAction: "manual",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [carryJournalPath(ctx.workspaceDir, ctx.wtName)] : []
  }),
  opaqueDescriptor({
    id: "workspace-unsubmit-guard",
    title: "unsubmit repository guard directory",
    scope: "workspace",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "ephemeral",
    readPolicy: "opaque",
    lockDomain: "workspace",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir ? [unsubmitGuardDir(ctx.workspaceDir)] : []
  }),
  opaqueDescriptor({
    id: "worktree-carry-guard",
    title: "carry guard directory",
    scope: "worktree",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "ephemeral",
    readPolicy: "opaque",
    lockDomain: "carry-guard",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [carryGuardDir(ctx.workspaceDir, ctx.wtName)] : []
  }),
  opaqueDescriptor({
    id: "worktree-submit-atomic",
    title: "submit atomic guard",
    scope: "worktree",
    pathKind: "directory",
    matchMode: "prefix",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "ephemeral",
    readPolicy: "opaque",
    lockDomain: "worktree",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [submitAtomicDir(ctx.workspaceDir, ctx.wtName)] : []
  }),
  customOpaqueDescriptor({
    id: "worktree-lock",
    title: "worktree lock",
    scope: "worktree",
    pathKind: "plain-file",
    lockDomain: "worktree",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [path17.join(ctx.workspaceDir, "worktrees", ctx.wtName, ".lock")] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir && ctx.wtName ? ownsExactPath(candidatePath, path17.join(ctx.workspaceDir, "worktrees", ctx.wtName, ".lock")) : false
  }),
  customOpaqueDescriptor({
    id: "worktree-lock-manager",
    title: "worktree lock manager",
    scope: "worktree",
    pathKind: "plain-file",
    lockDomain: "worktree",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [path17.join(ctx.workspaceDir, "worktrees", ctx.wtName, ".lock.lock")] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir && ctx.wtName ? ownsExactPath(candidatePath, path17.join(ctx.workspaceDir, "worktrees", ctx.wtName, ".lock.lock")) : false
  }),
  customOpaqueDescriptor({
    id: "worktree-scratch-index-lock",
    title: "worktree scratch index lock",
    scope: "worktree",
    pathKind: "plain-file",
    lockDomain: "worktree",
    classification: "ephemeral",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [path17.join(ctx.workspaceDir, "worktrees", ctx.wtName, "scratch.idx.lock")] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir && ctx.wtName ? ownsExactPath(candidatePath, path17.join(ctx.workspaceDir, "worktrees", ctx.wtName, "scratch.idx.lock")) : false
  }),
  customOpaqueDescriptor({
    id: "worktree-pending-temp",
    title: "worktree pending temp",
    scope: "worktree",
    pathKind: "json-file",
    lockDomain: "worktree",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [path17.join(ctx.workspaceDir, "worktrees", ctx.wtName, "pending.json.tmp.0.0")] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir && ctx.wtName ? ownsAtomicTempFile(candidatePath, pendingPath(ctx.workspaceDir, ctx.wtName)) : false
  }),
  customOpaqueDescriptor({
    id: "worktree-scratch-index-temp",
    title: "worktree scratch index temp",
    scope: "worktree",
    pathKind: "plain-file",
    lockDomain: "worktree",
    classification: "ephemeral",
    doctorAction: "prune",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [path17.join(path17.dirname(scratchIndexPath(ctx.workspaceDir, ctx.wtName)), `${path17.basename(scratchIndexPath(ctx.workspaceDir, ctx.wtName))}.tmp.0.0`)] : [],
    ownsPath: (candidatePath, ctx) => ctx.workspaceDir && ctx.wtName ? ownsAtomicTempFile(candidatePath, scratchIndexPath(ctx.workspaceDir, ctx.wtName)) : false
  }),
  opaqueDescriptor({
    id: "worktree-scratch-index",
    title: "scratch index",
    scope: "worktree",
    pathKind: "plain-file",
    matchMode: "exact",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "ephemeral",
    readPolicy: "opaque",
    lockDomain: "worktree",
    doctorAction: "none",
    resolvePaths: (ctx) => ctx.workspaceDir && ctx.wtName ? [scratchIndexPath(ctx.workspaceDir, ctx.wtName)] : []
  }),
  {
    id: "external-state-archive",
    title: "state export archive",
    scope: "external",
    pathKind: "external-artifact",
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "none",
    doctorAction: "manual",
    resolvePaths: () => [],
    inspect() {
      return externalArtifactInspection("external-state-archive", "state export archives are external artifacts chosen per command invocation.");
    },
    ownsPath: () => false
  },
  {
    id: "external-journal-archive",
    title: "journal export archive",
    scope: "external",
    pathKind: "external-artifact",
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "supporting",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "none",
    doctorAction: "manual",
    resolvePaths: () => [],
    inspect() {
      return externalArtifactInspection("external-journal-archive", "journal export archives are external artifacts chosen per command invocation.");
    },
    ownsPath: () => false
  },
  {
    id: "external-pack-archive",
    title: "pack archive",
    scope: "external",
    pathKind: "external-artifact",
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "important",
    classification: "durable",
    readPolicy: "opaque",
    lockDomain: "none",
    doctorAction: "manual",
    resolvePaths: () => [],
    inspect() {
      return externalArtifactInspection("external-pack-archive", "pack archives are external artifacts chosen per command invocation.");
    },
    ownsPath: () => false
  },
  {
    id: "external-vdiff-html",
    title: "vdiff HTML artifact",
    scope: "external",
    pathKind: "external-artifact",
    matchMode: "custom",
    schemaField: null,
    currentVersion: null,
    minReadableVersion: null,
    minWritableVersion: null,
    criticality: "derived",
    classification: "derived-discardable",
    readPolicy: "opaque",
    lockDomain: "none",
    doctorAction: "none",
    resolvePaths: () => [],
    inspect() {
      return externalArtifactInspection("external-vdiff-html", "vdiff HTML output is a user-selected external artifact.");
    },
    ownsPath: () => false
  }
];
var descriptorsById = new Map(persistentStoreDescriptors.map((descriptor) => [descriptor.id, descriptor]));
function listPersistentStoreDescriptors() {
  return persistentStoreDescriptors;
}
function persistentStoreDescriptor(id) {
  const descriptor = descriptorsById.get(id);
  if (!descriptor) {
    throw new Error(`unknown persistent store descriptor: ${id}`);
  }
  return descriptor;
}
function findPersistentStoreDescriptorForPath(candidatePath, ctx) {
  return findPersistentStoreForPath(persistentStoreDescriptors, candidatePath, ctx);
}
function assertCurrentPersistentStoreById(id, ctx) {
  return assertCurrentPersistentStore(persistentStoreDescriptor(id), ctx);
}
function migratePersistentStore(id, ctx) {
  const descriptor = persistentStoreDescriptor(id);
  return descriptor.migrate ? descriptor.migrate(ctx) : null;
}
function inspectSchemaTrackedStores(ctx, options = {}) {
  const skipIds = new Set(options.skipIds ?? []);
  return persistentStoreDescriptors.filter((descriptor) => !skipIds.has(descriptor.id)).filter((descriptor) => descriptor.currentVersion !== null).filter((descriptor) => descriptor.resolvePaths(ctx).length > 0).map((descriptor) => ({ descriptor, inspection: descriptor.inspect(ctx) }));
}

export {
  createGitIgnoreMatcher,
  readIndexPathBlobs,
  formatIndexLsFilesS,
  diffTokens,
  markerSizeForBlobs,
  threeWayMergeBlob,
  mergeTips,
  mergeCommits,
  buildTree2 as buildTree,
  unionChangedPaths,
  git,
  hashObjectForPath,
  hashObjectWriteBatchAsync,
  hashObjectNoWriteBatch,
  hashObjectForPathNoWrite,
  caseCollidingEntries,
  dirtyCollisionVariant,
  treeDroppingIndexEntry,
  resetIndexToRef,
  phantomEditPaths,
  phantomEditPathsFromStatus,
  filterAffectedPaths,
  catBlob,
  validateBlobObjectsBatch,
  revParse,
  resolveCommit,
  lookupBlobAt,
  lookupBlobsAtBatch,
  readBlobsAtBatch,
  catBlobsBatch,
  revListCount,
  countCommits,
  isAncestor,
  isAncestorAsync,
  remoteRefTip,
  firstCommit,
  originUrl,
  repositoryFromRemoteUrl,
  CONFIG_KEYS,
  REPO_DEFAULT_CONFIG_KEYS,
  CONFIG_DEFAULTS,
  isConfigKey,
  isRepoDefaultConfigKey,
  emptyConfig,
  configValue,
  setConfigValue,
  unsetConfigValue,
  parseConfigFile,
  worktreeListPorcelain,
  statusPorcelainV1ZStream,
  statusPorcelainV1ZScopedStream,
  ReconcileError,
  fetchUpstream,
  fetchUpstreamAsync,
  inspectReconcilePlan,
  reconcileBranch,
  pushFf,
  pushFfAsync,
  pushForceWithLeaseAsync,
  pushFailedMessage,
  updateRefCas,
  splitPathRev,
  resolveRev,
  pal,
  toRepoRel,
  resolveHaveBlob,
  worktreeForm,
  blobForm,
  worktreeFormAsync,
  worktreeFormAsyncValidatedBlob,
  writeWorktreeFiltered,
  writeWorktreeBytes,
  readHeadBlob,
  readHeadWorktreeForm,
  readHeadBlobAsync,
  DEFAULT_CL,
  DEFAULT_STREAM,
  isValidPendingClName,
  splitLines2 as splitLines,
  joinLines,
  chunkSignature,
  ownedChunkRanges,
  formatOwnedRanges,
  chunkViews,
  unresolvedAssignments,
  dropAssignments,
  dropAllAssignmentsForCl,
  materializeWithOwnership,
  materializeExcludingOwnership,
  changeSegments,
  SUBMIT_LOCK_STALE_MS,
  withLock,
  withIndependentHeartbeatLock,
  isLockHeld,
  readJsonStrict,
  writeJsonAtomic,
  readPending,
  readPendingStaleOpenedDiagnostics,
  readState,
  mutatePending,
  mutatePendingIfChanged,
  mutateState,
  findOpenedFile,
  fileVisibleForChangelist,
  fileHasVisibleChunksForChangelist,
  normalizePath,
  pruneEmptyNamedChangelists,
  ensureChangelist,
  journalDir,
  profileDir,
  profileSidequestsRoot,
  profileJournalDir,
  workspaceConfigPath,
  readGlobalSidequests,
  mutateGlobalSidequests,
  removeRepoSidequestEntries,
  readLegacyRepoSidequests,
  legacyRepoSidequestsPath,
  activeSidequestFor,
  publishActiveSidequestFor,
  remoteCommandBlockedInSidequest,
  sidequestEntryForWorktree,
  orphanedSidequestEntryByPath,
  isOrphanedSidequestWorktree,
  inspectStreamsFile,
  repairStreamsState,
  readStreams,
  currentStream,
  mutateStreams,
  reviewRef,
  updateStreamPrBinding,
  recordTipHistory,
  ensureVdiffBrowserProfileDir,
  recreateVdiffBrowserProfile,
  discoverRegisteredTempResidue,
  listPersistentStoreDescriptors,
  persistentStoreDescriptor,
  findPersistentStoreDescriptorForPath,
  assertCurrentPersistentStoreById,
  migratePersistentStore,
  inspectSchemaTrackedStores
};
