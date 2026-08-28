import { readState, mutateState } from "../workspace/pending.js";
import { readHeadDirect } from "../git/head.js";
import { pal } from "../git/pal.js";
import { SodaError } from "../errors.js";
import { pruneEmptyDirs } from "../util/pruneEmptyDirs.js";

export type StaleCheckoutResult =
  | { refreshed: false }
  | { refreshed: true; from: string; to: string };

/**
 * Sync an origin worktree that a from-inside sidequest finish advanced out of
 * band. That finish moved the worktree's ref to the fold (`to`) via CAS but left
 * the working tree at the pre-finish checkout (`from`), so the files on disk lag
 * HEAD. Left alone, reconcile would classify the advance as a clean
 * fast-forward and auto-discovery would then read the stale files as a
 * reverse-pending edit, and a later submit would fold the merge back out.
 *
 * This runs BEFORE reconcile so the worktree matches HEAD by the time drift is
 * classified. It only resets when the worktree still matches `from` exactly:
 * genuine uncommitted work in the origin worktree blocks loudly and keeps the
 * marker so a retry after the user resolves it still refreshes.
 */
export async function refreshStaleCheckout(
  workspaceDir: string,
  wtName: string,
  repoRoot: string,
): Promise<StaleCheckoutResult> {
  const marker = readState(workspaceDir, wtName).staleCheckout;
  if (!marker) {
    return { refreshed: false };
  }
  const { from, to } = marker;

  const head = readHeadDirect(repoRoot).sha;
  if (head !== to) {
    // The worktree moved past the recorded fold (a later commit or reset). Our
    // refresh no longer applies; drop the marker and let normal reconcile run.
    await clearMarker(workspaceDir, wtName);
    return { refreshed: false };
  }

  // With HEAD at `to` but the checkout still at `from`, git status compares the
  // stale files against the fold and reports the fold's own paths as changes.
  // Comparing the working tree against `from` instead isolates GENUINE edits:
  // an empty diff proves the worktree is purely the stale checkout (safe to
  // reset); any entry is real uncommitted work.
  const diff = pal.diff.nameStatusZ(from, repoRoot);
  if (diff.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: could not inspect the origin worktree at ${repoRoot} to finish syncing a folded sidequest: ${diff.stderr.trim()}`,
    });
  }
  if (diff.stdout.trim().length > 0) {
    const paths = diff.stdout
      .split("\0")
      .filter((_, i) => i % 2 === 1)
      .filter((p) => p.length > 0);
    throw new SodaError({
      sdMessage:
        `soda: the origin worktree has uncommitted changes that predate a folded sidequest ` +
        `(${paths.join(", ")}).`,
      hint:
        `A sidequest was finished from inside its own worktree and folded into this worktree's ref ` +
        `(now at ${to}). Commit or revert these changes, then re-run to sync the worktree to the fold.`,
    });
  }

  const reset = pal.worktree.resetHard(to, repoRoot);
  if (reset.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: could not sync the origin worktree at ${repoRoot} to the folded sidequest commit ${to}: ${reset.stderr.trim()}`,
    });
  }

  const delta = pal.diff.nameStatusZBetween(from, to, repoRoot);
  if (delta.status === 0) {
    const deletedPaths = /* SAFETY: asserted as string[]. */ [] as string[];
    const parts = delta.stdout.split("\0");
    for (let i = 0; i + 1 < parts.length; i += 2) {
      const status = parts[i];
      const rel = parts[i + 1];
      if (status.startsWith("D") && rel.length > 0) {
        deletedPaths.push(rel);
      }
    }
    pruneEmptyDirs(repoRoot, deletedPaths);
  }

  await clearMarker(workspaceDir, wtName);
  return { refreshed: true, from, to };
}

async function clearMarker(workspaceDir: string, wtName: string): Promise<void> {
  await mutateState(workspaceDir, wtName, (s) => {
    delete s.staleCheckout;
  });
}
