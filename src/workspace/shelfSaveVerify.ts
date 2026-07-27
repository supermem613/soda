import path from "node:path";
import { fs } from "../platform/hostFs.js";
import { resolveHaveBlob, worktreeForm } from "../git/materialize.js";
import type { PendingState } from "../domain/types.js";

/**
 * Repo-relative paths in `cl` whose working-tree bytes do NOT match the have-rev
 * that `sd shelf save` restores them to. An empty result means the one-way
 * transform left a clean tree.
 *
 * Save promises to drain a change AND return every file it touched to its
 * committed have-rev. A restore write can be reported as applied while the
 * worktree still holds the pre-revert bytes under extreme IO contention, which
 * would silently leave the tree half-transformed even though the work is safely
 * archived. Recomputing the expected restored bytes here lets save turn that
 * silent state into a loud, recoverable failure instead of reporting a clean
 * result it did not deliver.
 *
 * Chunk-split edits are skipped: reverting one change legitimately leaves the
 * other changes' chunks in the file, so its restored form is not the whole-file
 * have-rev and cannot be verified byte-for-byte against a single blob.
 */
export function collectUnrestoredPaths(pending: PendingState, cl: string, repoRoot: string): string[] {
  const files = pending.changelists[cl]?.files ?? [];
  const ownership = pending.chunkOwnership ?? {};
  const unrestored: string[] = [];
  for (const f of files) {
    const rel = path.relative(repoRoot, f.workspacePath).split(path.sep).join("/");
    if ((ownership[f.depotPath]?.length ?? 0) > 0) {
      continue;
    }
    if (f.action === "add") {
      // Reverting an add unlinks the file; a lingering file is a failed revert.
      if (fs.existsSync(f.workspacePath)) {
        unrestored.push(rel);
      }
      continue;
    }
    if (!f.haveRev || f.haveRev === "0") {
      continue;
    }
    // An unresolvable have-revision must fail loudly. Save promises it restored
    // every file to committed content, so a have-revision naming no committed
    // content cannot be reported as a clean result.
    let blobSha: string;
    try {
      blobSha = resolveHaveBlob(f.haveRev, rel, repoRoot);
    } catch {
      unrestored.push(rel);
      continue;
    }
    let expected: Buffer;
    try {
      expected = worktreeForm(repoRoot, rel, { blobSha });
    } catch {
      // Save cannot certify restored content it could not materialize so an
      // unreadable have-revision is reported rather than passed as clean.
      unrestored.push(rel);
      continue;
    }
    let actual: Buffer;
    try {
      actual = fs.readFileSync(f.workspacePath);
    } catch {
      unrestored.push(rel);
      continue;
    }
    if (!expected.equals(actual)) {
      unrestored.push(rel);
    }
  }
  return unrestored;
}
