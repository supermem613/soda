import { writeWorktreeFiltered } from "../git/materialize.js";
import { pal } from "../git/pal.js";
import { lookupBlobAt, phantomEditPaths } from "../git/plumbing.js";

/**
 * Repo-relative paths that are phantom-dirty: worktree-modified per `git
 * status` yet byte-identical to HEAD once git's clean filters and gitattributes
 * are applied. Detection only, no worktree mutation. Returns an empty array
 * when git status cannot be read so callers never act on a partial view.
 */
export function phantomDirtyPaths(repoRoot: string): string[] {
  const status = pal.index.statusFull(repoRoot);
  if (status.status !== 0) {
    return [];
  }
  const candidates: string[] = [];
  for (const record of status.stdout.split("\0")) {
    if (record.length < 3) {
      continue;
    }
    const xy = record.slice(0, 2);
    const rel = record.slice(3);
    if (rel.length === 0 || rel.endsWith("/")) {
      continue;
    }
    // Only worktree-modified tracked files can be autocrlf phantoms. Untracked
    // (`?`), ignored (`!`), and staged-only changes are excluded so nothing
    // outside the worktree-vs-index divergence is considered.
    if (xy !== " M") {
      continue;
    }
    candidates.push(rel);
  }
  return [...phantomEditPaths(repoRoot, candidates)];
}

export function statusRecordsWithoutPhantoms(
  repoRoot: string,
  statusStdout: string,
  knownPhantoms = phantomDirtyPaths(repoRoot),
): string[] {
  const phantoms = new Set(knownPhantoms);
  return statusStdout.split("\0").filter(Boolean).filter((entry) => {
    const xy = entry.slice(0, 2);
    return xy !== " M" || !phantoms.has(entry.slice(3));
  });
}

/**
 * Restore phantom-dirty tracked paths to their HEAD form and return the paths
 * that were restored.
 *
 * See {@link phantomDirtyPaths} for what makes a path phantom-dirty. Native
 * `git merge --ff-only` refuses to advance across such a path when the incoming
 * commit also touches it, even though no real edit would be lost. Restoring the
 * path from HEAD is content-preserving because the two forms are equal after
 * filters, and it clears the stale worktree bytes so the fast-forward can
 * proceed.
 *
 * INVARIANT: only paths with no real diff against HEAD are ever touched. A path
 * with a genuine edit is never in the returned set and is never restored, so a
 * real change can never be discarded here.
 */
export function healPhantomDirtyPaths(repoRoot: string): string[] {
  const phantoms = phantomDirtyPaths(repoRoot);
  if (phantoms.length === 0) {
    return [];
  }
  const healed: string[] = [];
  for (const rel of phantoms) {
    // Prefer in-process smudge materialize: phantoms already match HEAD after
    // clean filters, so rewriting checkout form clears status without git.
    // Fall back to checkout when the blob is unavailable (packed-only/MemoryPal).
    const blob = lookupBlobAt("HEAD", rel, repoRoot);
    if (blob) {
      try {
        writeWorktreeFiltered(repoRoot, rel, { blobSha: blob });
        healed.push(rel);
        continue;
      } catch {
        // Fall through to checkout.
      }
    }
    const restore = pal.worktree.checkoutPath("HEAD", rel, repoRoot);
    if (restore.status !== 0) {
      throw new Error(`failed to restore phantom-dirty path ${rel}: ${restore.stderr.trim()}`);
    }
    healed.push(rel);
  }
  return healed;
}
