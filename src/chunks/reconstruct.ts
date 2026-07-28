import { pal } from "../git/pal.js";

/**
 * HEAD blob reader shared by the chunk-aware byte paths. Per-changelist byte
 * reconstruction lives in chunks/ownership.ts (materializeWithOwnership); this
 * module only fetches the HEAD pre-image that reconstruction aligns against.
 */

/** HEAD blob bytes for a repo-relative path, or null when absent from HEAD. */
export function readHeadBlob(repoRoot: string, repoRel: string): Buffer | null {
  const r = pal.objects.showBlob(`HEAD:${repoRel}`, repoRoot);
  return r.status === 0 ? r.stdout : null;
}

/** Uncapped async twin used when the HEAD blob may exceed the synchronous git buffer cap. */
export async function readHeadBlobAsync(repoRoot: string, repoRel: string): Promise<Buffer | null> {
  const r = await pal.objects.showBlobAsync(`HEAD:${repoRel}`, repoRoot);
  return r.status === 0 ? r.stdout : null;
}
