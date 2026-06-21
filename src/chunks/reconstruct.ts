import { gitBuf } from "../git/plumbing.js";
import { alignLines, assignAll } from "./align.js";
import { materializeClBlob } from "./materialize.js";

/**
 * Shared byte-production for the chunk engine. submit, pack, and shelve all
 * need the same answer to one question: what bytes does changelist `cl`
 * contribute for this file? This is the single seam that replaces a raw
 * worktree read so every output path becomes chunk-aware together.
 */

/** HEAD blob bytes for a repo-relative path, or null when absent from HEAD. */
export function readHeadBlob(repoRoot: string, repoRel: string): Buffer | null {
  const r = gitBuf(["show", `HEAD:${repoRel}`], { cwd: repoRoot });
  return r.status === 0 ? r.stdout : null;
}

/**
 * Reconstruct the bytes a changelist contributes for a TEXT file edit. With no
 * chunk ownership recorded the file's changes are wholly owned by `cl`, so the
 * result is byte-identical to the worktree; the divergence appears only once
 * ownership splits a file's changes across changelists. Binary files never come
 * here — they stay whole-file and are read raw by the caller.
 */
export function reconstructTextBlobForCl(headBytes: Buffer, workBytes: Buffer, cl: string): Buffer {
  const segments = alignLines(headBytes, workBytes);
  const regions = assignAll(segments, cl);
  return materializeClBlob(regions, cl);
}
