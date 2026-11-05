import path from "node:path";

import { fs } from "../platform/hostFs.js";
import type { CaseVariant } from "./caseCollision.js";
import { resolveGitDir } from "./head.js";

type IndexRecord = CaseVariant & { stage: number };

export interface IndexStageEntry {
  path: string;
  mode: string;
  oid: string;
  stage: number;
}

/**
 * Read every logical entry in the worktree index, including nonzero conflict
 * stages. Returns null when the native index is missing or unsupported so a
 * caller that needs the full view can fall back to `git ls-files --stage -z`.
 */
export function readIndexStageEntries(repoRoot: string): IndexStageEntry[] | null {
  const records = readIndexRecords(repoRoot);
  if (!records) {
    return null;
  }
  return records.map((entry) => ({
    path: entry.path,
    mode: entry.mode ?? "000000",
    oid: entry.blob,
    stage: entry.stage,
  }));
}

/**
 * Read path + blob pairs from the worktree `.git/index` without spawning git.
 * Used by case-collision detection so status/doctor/reconcile avoid `ls-files -s`
 * on real-disk repos. Returns null when the index is missing, locked-unreadable,
 * or not a supported DIRC layout so callers fall back to git.
 *
 * INVARIANT: only stage-0 entries are returned (same as `git ls-files -s` default
 * for collision checks). SHA-1 (20) and SHA-256 (32) object ids are both accepted.
 */
export function readIndexPathBlobs(repoRoot: string): CaseVariant[] | null {
  const records = readIndexRecords(repoRoot);
  if (!records) {
    return null;
  }
  return records
    .filter((entry) => entry.stage === 0 && ((Number.parseInt(entry.mode ?? "0", 8) & 0xf000) !== 0xe000))
    .map(({ path: relPath, blob, mode }) => ({ path: relPath, blob, mode }));
}

/**
 * Emit `git ls-files -s` text from the worktree index, including linked gitdirs.
 * Returns null when the index cannot be parsed so callers can fall back to git.
 */
export function formatIndexLsFilesS(repoRoot: string): string | null {
  const records = readIndexRecords(repoRoot);
  if (!records) {
    return null;
  }
  if (records.length === 0) {
    return "";
  }
  return `${records.map((entry) => `${entry.mode ?? "000000"} ${entry.blob} ${entry.stage}\t${entry.path}`).join("\n")}\n`;
}

function readIndexRecords(repoRoot: string): IndexRecord[] | null {
  let gitDir: string;
  try {
    gitDir = resolveGitDir(repoRoot);
  } catch {
    return null;
  }
  const indexPath = path.join(gitDir, "index");
  let buf: Buffer;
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
  const checksumStart = buf.length - oidLen;
  if (checksumStart < 12) {
    return null;
  }

  const entries: IndexRecord[] = [];
  let offset = 12;
  let previousPath = "";
  for (let i = 0; i < entryCount; i += 1) {
    const start = offset;
    const fixed = 40 + oidLen + 2;
    if (offset + fixed > checksumStart) {
      return null;
    }
    const mode = buf.readUInt32BE(offset + 24);
    const oid = buf.subarray(offset + 40, offset + 40 + oidLen).toString("hex");
    const flags = buf.readUInt16BE(offset + 40 + oidLen);
    offset += fixed;
    if (version >= 3 && (flags & 0x4000) !== 0) {
      if (offset + 2 > checksumStart) {
        return null;
      }
      offset += 2;
    }
    const stage = (flags >> 12) & 0x3;
    const nameLenHint = flags & 0x0fff;
    const named = consumeIndexName(buf, offset, start, version, nameLenHint, previousPath, checksumStart);
    if (!named) {
      return null;
    }
    offset = named.offset;
    previousPath = named.path;
    const relPath = named.path;
    if (!relPath || relPath.includes("\0")) {
      return null;
    }
    // Index stores mode as a native uint32 (e.g. 0o100644); emit git's 6-digit form.
    const modeOct = (mode & 0o777777).toString(8).padStart(6, "0");
    entries.push({ path: relPath, blob: oid, mode: modeOct, stage });
  }
  if (!validateIndexExtensions(buf, offset, checksumStart)) {
    return null;
  }
  return entries;
}

function validateIndexExtensions(buf: Buffer, offset: number, checksumStart: number): boolean {
  if (offset > checksumStart) {
    return false;
  }
  while (offset < checksumStart) {
    if (checksumStart - offset < 8) {
      return false;
    }
    const signature = buf.toString("ascii", offset, offset + 4);
    if (!/^[A-Za-z]{4}$/.test(signature)) {
      return false;
    }
    const size = buf.readUInt32BE(offset + 4);
    const dataStart = offset + 8;
    if (size > checksumStart - dataStart) {
      return false;
    }
    // Lowercase extension signatures are mandatory to understand. In
    // particular, `link` carries split-index replacements/deletions and
    // cannot be treated as an empty ordinary index.
    if (signature[0] === signature[0]!.toLowerCase()) {
      return false;
    }
    // Uppercase extensions do not change the logical entry list parsed above.
    offset = dataStart + size;
  }
  return offset === checksumStart;
}

function detectOidLength(gitDir: string, buf: Buffer, version: number, entryCount: number): number {
  try {
    const config = fs.readFileSync(path.join(gitDir, "config"), "utf8");
    if (/objectformat\s*=\s*sha256/i.test(config)) {
      return 32;
    }
    if (/objectformat\s*=\s*sha1/i.test(config)) {
      return 20;
    }
  } catch {
    // Fall through to structural probe.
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

function probeOidLength(buf: Buffer, version: number, entryCount: number, oidLen: number): boolean {
  const checksumStart = buf.length - oidLen;
  if (checksumStart < 12) {
    return false;
  }
  let offset = 12;
  let previousPath = "";
  for (let i = 0; i < entryCount; i += 1) {
    const start = offset;
    const fixed = 40 + oidLen + 2;
    if (offset + fixed > checksumStart) {
      return false;
    }
    const flags = buf.readUInt16BE(offset + 40 + oidLen);
    offset += fixed;
    if (version >= 3 && (flags & 0x4000) !== 0) {
      if (offset + 2 > checksumStart) {
        return false;
      }
      offset += 2;
    }
    const named = consumeIndexName(buf, offset, start, version, flags & 0x0fff, previousPath, checksumStart);
    if (!named) {
      return false;
    }
    offset = named.offset;
    previousPath = named.path;
  }
  return offset <= checksumStart;
}

function decodeVarint(buf: Buffer, offset: number, limit: number): { value: number; offset: number } | null {
  if (offset >= limit) {
    return null;
  }
  let current = buf[offset]!;
  offset += 1;
  let value = current & 127;
  while ((current & 128) !== 0) {
    value += 1;
    if (value === 0 || value > Number.MAX_SAFE_INTEGER >> 7) {
      return null;
    }
    if (offset >= limit) {
      return null;
    }
    current = buf[offset]!;
    offset += 1;
    value = (value << 7) + (current & 127);
  }
  return { value, offset };
}

function consumeIndexName(
  buf: Buffer,
  offset: number,
  start: number,
  version: number,
  nameLenHint: number,
  previousPath: string,
  limit: number,
): { path: string; offset: number } | null {
  if (version >= 4) {
    const decoded = decodeVarint(buf, offset, limit);
    if (!decoded) {
      return null;
    }
    if (decoded.value > previousPath.length) {
      return null;
    }
    const nul = buf.indexOf(0, decoded.offset);
    if (nul < 0 || nul >= limit) {
      return null;
    }
    const suffix = buf.subarray(decoded.offset, nul).toString("utf8");
    return {
      path: previousPath.slice(0, previousPath.length - decoded.value) + suffix,
      offset: nul + 1,
    };
  }
  let pathBytes: Buffer;
  let next = offset;
  if (nameLenHint < 0x0fff) {
    if (next + nameLenHint + 1 > limit) {
      return null;
    }
    pathBytes = buf.subarray(next, next + nameLenHint);
    if (buf[next + nameLenHint] !== 0) {
      return null;
    }
    next += nameLenHint + 1;
  } else {
    const nul = buf.indexOf(0, next);
    if (nul < 0 || nul >= limit) {
      return null;
    }
    pathBytes = buf.subarray(next, nul);
    next = nul + 1;
  }
  const pad = (8 - ((next - start) % 8)) % 8;
  next += pad;
  if (next > limit) {
    return null;
  }
  return { path: pathBytes.toString("utf8"), offset: next };
}
