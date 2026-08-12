import path from "node:path";

import { fs } from "../platform/hostFs.js";
import type { CaseVariant } from "./caseCollision.js";
import { resolveGitDir } from "./head.js";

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

  const entries: CaseVariant[] = [];
  let offset = 12;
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
    if (version >= 3 && (flags & 0x4000) !== 0) {
      if (offset + 2 > buf.length) {
        return null;
      }
      offset += 2;
    }
    const stage = (flags >> 12) & 0x3;
    const nameLenHint = flags & 0x0fff;
    let pathBytes: Buffer;
    if (nameLenHint < 0x0fff) {
      if (offset + nameLenHint + 1 > buf.length) {
        return null;
      }
      pathBytes = buf.subarray(offset, offset + nameLenHint);
      if (buf[offset + nameLenHint] !== 0) {
        return null;
      }
      offset += nameLenHint + 1;
    } else {
      const nul = buf.indexOf(0, offset);
      if (nul < 0) {
        return null;
      }
      pathBytes = buf.subarray(offset, nul);
      offset = nul + 1;
    }
    const entryLen = offset - start;
    const pad = (8 - (entryLen % 8)) % 8;
    offset += pad;
    if (stage !== 0) {
      continue;
    }
    if ((mode & 0xf000) === 0xe000) {
      continue;
    }
    const relPath = pathBytes.toString("utf8");
    if (!relPath || relPath.includes("\0")) {
      return null;
    }
    // Index stores mode as a native uint32 (e.g. 0o100644); emit git's 6-digit form.
    const modeOct = (mode & 0o777777).toString(8).padStart(6, "0");
    entries.push({ path: relPath, blob: oid, mode: modeOct });
  }
  return entries;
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
    const entryLen = offset - start;
    offset += (8 - (entryLen % 8)) % 8;
  }
  return offset + oidLen <= buf.length;
}
