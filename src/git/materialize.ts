import path from "node:path";

import { fs } from "../platform/hostFs.js";
import { catFileFiltered, hashObjectWrite } from "./plumbing.js";

/**
 * Repo-relative POSIX path for an absolute worktree path. The filter plumbing
 * rejects backslashes and absolute paths, so callers that hold an absolute path
 * normalize through this before handing it to worktreeForm/writeWorktreeFiltered.
 */
export function toRepoRel(repoRoot: string, abs: string): string {
  return path.relative(repoRoot, abs).split(path.sep).join("/");
}

/**
 * Source for materialized worktree content: either an existing committed blob
 * (by sha) or raw bytes. Bytes are content in git's stored/blob form (for
 * example a merge-resolved buffer); they are stored verbatim into the object
 * store (no clean filter reapplied) and then smudged back out, so the
 * round-trip matches a native checkout even under a non-idempotent custom
 * clean filter.
 */
export type MaterializeSource = { blobSha: string } | { bytes: Buffer };

/**
 * Committed content in the working-tree form git would write for repoRel: the
 * per-path smudge filter plus eol/autocrlf conversion applied. This is the
 * checkout-parity form that git compares the working tree against, so callers
 * that write it leave the path clean instead of falsely modified.
 */
export function worktreeForm(repoRoot: string, repoRel: string, src: MaterializeSource): Buffer {
  const sha = "blobSha" in src ? src.blobSha : hashObjectWrite(src.bytes, repoRoot);
  return catFileFiltered(sha, repoRel, repoRoot);
}

/**
 * Write committed content to the worktree in git's checkout form for repoRel,
 * so soda-written files are byte-identical to a native `git checkout`. Replaces
 * raw `fs.writeFileSync(catBlob(...))`, which bypasses git's eol/clean-smudge
 * filters and leaves the path spuriously modified on autocrlf, LFS, and
 * custom-filter repos. Returns the bytes written. File mode is left to the
 * platform default so this does not alter existing exec-bit behavior.
 */
export function writeWorktreeFiltered(repoRoot: string, repoRel: string, src: MaterializeSource): Buffer {
  const bytes = worktreeForm(repoRoot, repoRel, src);
  const abs = path.join(repoRoot, ...repoRel.split("/"));
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, bytes);
  return bytes;
}
