import { pal } from "../git/pal.js";
import { readHeadDirect } from "../git/head.js";
import { lookupBlobAt } from "../git/plumbing.js";
import { worktreeForm } from "../git/materialize.js";

/**
 * HEAD blob reader shared by the chunk-aware byte paths. Per-changelist byte
 * reconstruction lives in chunks/ownership.ts (materializeWithOwnership); this
 * module only fetches the HEAD pre-image that reconstruction aligns against.
 */

/**
 * HEAD bytes in git's clean/blob form for a repo-relative path, or null when
 * absent from HEAD. This is correct only when comparing against other blob-form
 * bytes. Use readHeadWorktreeForm whenever HEAD is compared or diffed against
 * bytes read from the working tree, because it returns git's checkout/smudge
 * form.
 */
export function readHeadBlob(repoRoot: string, repoRel: string): Buffer | null {
  const r = pal.objects.showBlob(`HEAD:${repoRel}`, repoRoot);
  return r.status === 0 ? r.stdout : null;
}

/** HEAD bytes in git's checkout/smudge form, or null when absent from HEAD. */
export function readHeadWorktreeForm(repoRoot: string, repoRel: string): Buffer | null {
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

/** Uncapped async twin used when the HEAD blob may exceed the synchronous git buffer cap. */
export async function readHeadBlobAsync(repoRoot: string, repoRel: string): Promise<Buffer | null> {
  const r = await pal.objects.showBlobAsync(`HEAD:${repoRel}`, repoRoot);
  return r.status === 0 ? r.stdout : null;
}
