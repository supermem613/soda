import crypto from "node:crypto";
import path from "node:path";

import { fs } from "../platform/hostFs.js";
import { requireGitBackend } from "../platform/proc.js";
import { resolveGitDir } from "./head.js";
import type { GitResult } from "./plumbing.js";

/**
 * Apply `git update-index --index-info` lines to the worktree index without
 * spawning git. Covers the finish/heal refresh path: stage-0 oid/mode upserts
 * and deletes on a SHA-1 DIRC v2/v3 index with no conflict stages.
 *
 * Returns null to fall through when the layout is unsupported (MemoryPal,
 * SHA-256, conflict stages, lock held, parse failure).
 *
 * INVARIANT: trailing checksum is SHA-1 over the bytes before it. Extensions
 * are dropped; git rebuilds cache-tree on the next write-tree. Stat fields are
 * taken from the worktree file when present so status does not spuriously
 * rehash; missing worktree files keep zeroed stats (delete path removes the
 * entry entirely).
 */
/**
 * Replace the live index with a full stage-0 entry set (read-tree shape).
 * Used by resetIndexToRef so case-fold resolution need not spawn git.
 * Returns null on MemoryPal / SHA-256 / lock / write failure.
 */
export function writeFullIndexViaFs(
  repoRoot: string,
  entriesIn: Array<{ mode: number; oidHex: string; path: string; skipWorktree?: boolean }>,
): GitResult | null {
  if (requireGitBackend().hasRepo?.(repoRoot) === true) {
    return null;
  }
  let gitDir: string;
  try {
    gitDir = resolveGitDir(repoRoot);
  } catch {
    return null;
  }
  try {
    const config = fs.readFileSync(path.join(gitDir, "config"), "utf8");
    if (/objectformat\s*=\s*sha256/i.test(config)) {
      return null;
    }
  } catch {
    // Assume sha1.
  }

  const oidLen = 20;
  // CE_SKIP_WORKTREE lives in the v3 extended flags word (bit 14).
  const skipWorktreeBit = 0x4000;
  const entries: IndexEntry[] = [];
  for (const e of entriesIn) {
    if (!e.path || e.path.includes("\0") || path.isAbsolute(e.path) || e.path.includes("\\")) {
      return null;
    }
    const oid = Buffer.from(e.oidHex.toLowerCase(), "hex");
    if (oid.length !== oidLen) {
      return null;
    }
    const stats = statForIndex(path.join(repoRoot, e.path));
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
      flagsExtra: e.skipWorktree ? skipWorktreeBit : 0,
    });
  }
  entries.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  return commitIndexBytes(gitDir, entries, oidLen);
}

export function applyIndexInfoViaFs(repoRoot: string, indexInfo: string): GitResult | null {
  if (requireGitBackend().hasRepo?.(repoRoot) === true) {
    return null;
  }
  let gitDir: string;
  try {
    gitDir = resolveGitDir(repoRoot);
  } catch {
    return null;
  }
  try {
    const config = fs.readFileSync(path.join(gitDir, "config"), "utf8");
    if (/objectformat\s*=\s*sha256/i.test(config)) {
      return null;
    }
  } catch {
    // Assume sha1 when config is unreadable; structural probe still gates.
  }

  const indexPath = path.join(gitDir, "index");
  let buf: Buffer;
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
  // Conflicted indexes keep higher stages; do not rewrite those.
  if (parsed.entries.some((e) => e.stage !== 0)) {
    return null;
  }

  const byPath = new Map<string, IndexEntry>();
  for (const e of parsed.entries) {
    byPath.set(e.path, e);
  }

  for (const rawLine of indexInfo.split(/\r?\n/)) {
    const line = rawLine.trimEnd();
    if (!line) {
      continue;
    }
    const tab = line.indexOf("\t");
    if (tab < 0) {
      return null;
    }
    const meta = line.slice(0, tab).trim();
    const relPath = line.slice(tab + 1);
    if (!relPath || relPath.includes("\0") || path.isAbsolute(relPath) || relPath.includes("\\")) {
      return null;
    }
    const m = meta.match(/^(\d+) ([0-9a-f]{40})$/i);
    if (!m) {
      return null;
    }
    const modeNum = Number.parseInt(m[1]!, 8);
    const oidHex = m[2]!.toLowerCase();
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
    const stats = statForIndex(path.join(repoRoot, relPath));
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
      flagsExtra: prev?.flagsExtra ?? 0,
    });
  }

  const ordered = [...byPath.values()].sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  return commitIndexBytes(gitDir, ordered, oidLen);
}

function commitIndexBytes(gitDir: string, ordered: IndexEntry[], oidLen: number): GitResult | null {
  const indexPath = path.join(gitDir, "index");
  const lockPath = `${indexPath}.lock`;
  // Emit DIRC v2 unless any entry needs extended flags (skip-worktree / intent).
  const needsV3 = ordered.some((e) => (e.flagsExtra & 0xffff) !== 0);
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
      // lock cleanup best-effort
    }
    return null;
  }
}

type IndexEntry = {
  ctimeSec: number;
  ctimeNsec: number;
  mtimeSec: number;
  mtimeNsec: number;
  dev: number;
  ino: number;
  mode: number;
  uid: number;
  gid: number;
  size: number;
  oid: Buffer;
  stage: number;
  path: string;
  flagsExtra: number;
};

function probeEntries(buf: Buffer, version: number, entryCount: number, oidLen: number): boolean {
  let offset = 12;
  for (let i = 0; i < entryCount; i += 1) {
    const start = offset;
    const fixed = 40 + oidLen + 2;
    if (offset + fixed > buf.length) {
      return false;
    }
    const flags = buf.readUInt16BE(offset + 40 + oidLen);
    offset += fixed;
    if (version >= 3 && (flags & 0x4000) !== 0) {
      if (offset + 2 > buf.length) {
        return false;
      }
      offset += 2;
    }
    const nameLenHint = flags & 0x0fff;
    if (nameLenHint < 0x0fff) {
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
    offset += (8 - ((offset - start) % 8)) % 8;
  }
  return offset + oidLen <= buf.length;
}

function parseEntries(
  buf: Buffer,
  version: number,
  entryCount: number,
  oidLen: number,
): { entries: IndexEntry[] } | null {
  const entries: IndexEntry[] = [];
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
    if (version >= 3 && (flags & 0x4000) !== 0) {
      if (offset + 2 > buf.length) {
        return null;
      }
      flagsExtra = buf.readUInt16BE(offset);
      offset += 2;
    }
    const stage = (flags >> 12) & 0x3;
    const nameLenHint = flags & 0x0fff;
    let pathBytes: Buffer;
    if (nameLenHint < 0x0fff) {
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
    offset += (8 - ((offset - start) % 8)) % 8;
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
      flagsExtra,
    });
  }
  return { entries };
}

function serializeEntries(entries: IndexEntry[], version: number, oidLen: number): Buffer {
  const chunks: Buffer[] = [];
  for (const e of entries) {
    const pathBytes = Buffer.from(e.path, "utf8");
    const nameLen = pathBytes.length;
    const nameLenHint = nameLen < 0x0fff ? nameLen : 0x0fff;
    const extended = version >= 3 && e.flagsExtra !== 0;
    let flags = ((e.stage & 0x3) << 12) | nameLenHint;
    if (extended) {
      flags |= 0x4000;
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
      ext.writeUInt16BE(e.flagsExtra & 0xffff, 0);
      parts.push(ext);
    }
    parts.push(pathBytes, Buffer.from([0]));
    let entry = Buffer.concat(parts);
    const pad = (8 - (entry.length % 8)) % 8;
    if (pad) {
      entry = Buffer.concat([entry, Buffer.alloc(pad)]);
    }
    chunks.push(entry);
  }
  return Buffer.concat(chunks);
}

type StatForIndexResultContract = {
  ctimeSec: number;
  ctimeNsec: number;
  mtimeSec: number;
  mtimeNsec: number;
  dev: number;
  ino: number;
  uid: number;
  gid: number;
  size: number;
};
function statForIndex(absPath: string): StatForIndexResultContract {
  try {
    const st = fs.statSync(absPath);
    const ctimeMs = st.ctimeMs;
    const mtimeMs = st.mtimeMs;
    return {
      ctimeSec: Math.floor(ctimeMs / 1000) >>> 0,
      ctimeNsec: Math.floor((ctimeMs % 1000) * 1e6) >>> 0,
      mtimeSec: Math.floor(mtimeMs / 1000) >>> 0,
      mtimeNsec: Math.floor((mtimeMs % 1000) * 1e6) >>> 0,
      dev: Number(st.dev) >>> 0,
      ino: Number(st.ino) >>> 0,
      uid: Number(st.uid) >>> 0,
      gid: Number(st.gid) >>> 0,
      size: Number(st.size) >>> 0,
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
      size: 0,
    };
  }
}
