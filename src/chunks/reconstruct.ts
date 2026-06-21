import { gitBuf } from "../git/plumbing.js";

/**
 * HEAD blob reader shared by the chunk-aware byte paths. Per-changelist byte
 * reconstruction lives in chunks/ownership.ts (materializeWithOwnership); this
 * module only fetches the HEAD pre-image that reconstruction aligns against.
 */

/** HEAD blob bytes for a repo-relative path, or null when absent from HEAD. */
export function readHeadBlob(repoRoot: string, repoRel: string): Buffer | null {
  const r = gitBuf(["show", `HEAD:${repoRel}`], { cwd: repoRoot });
  return r.status === 0 ? r.stdout : null;
}
