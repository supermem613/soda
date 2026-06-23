import { readHeadDirect } from "../git/head.js";
import { isAncestor } from "../git/plumbing.js";
import { mutateState, readState } from "../workspace/pending.js";

export type DriftKind =
  | "none"
  | "ff-advanced"
  | "ff-rewound"
  | "diverged"
  | "rewrite"
  | "branch-switched"
  | "initial";

export interface ReconcileReport {
  drift: DriftKind;
  before: string | null;
  after: string | null;
  message: string | null;
}

/**
 * D8: lazy reconciliation at the start of every command. Happy path is
 * zero-spawn — read .git/HEAD via fs and compare to workspace.state.lastKnownHEAD.
 * If equal we're done. Anything else triggers one or two git spawns to
 * classify the drift and update state.
 *
 * Auto-refresh policy: every drift kind updates lastKnownHEAD in place,
 * so the workspace is always current after this call. Benign fast-forward
 * advances (ff-advanced, initial) return a null message because the user
 * has nothing to act on. Risky drifts (ff-rewound, rewrite, unborn HEAD)
 * return a message that callers log on stderr so the user notices before
 * submitting pending edits against the wrong line of history.
 */
export async function reconcile(workspaceDir: string, wtName: string, repoRoot: string): Promise<ReconcileReport> {
  const head = readHeadDirect(repoRoot);
  const headSha = head.sha;
  const state = readState(workspaceDir, wtName);
  const before = state.lastKnownHEAD;

  if (before === headSha) {
    // Happy path: zero git spawn. Touch lastReconcileAt only if it's the
    // first call (avoid an extra disk write on every invocation).
    if (!state.lastReconcileAt) {
      await mutateState(workspaceDir, wtName, (s) => {
        s.lastReconcileAt = new Date().toISOString();
      });
    }
    return { drift: "none", before, after: headSha, message: null };
  }

  let drift: DriftKind = "diverged";
  let message: string | null = null;

  if (!before && headSha) {
    drift = "initial";
    message = null;
  } else if (before && headSha) {
    const beforeIsAncOfAfter = isAncestor(before, headSha, repoRoot);
    const afterIsAncOfBefore = isAncestor(headSha, before, repoRoot);
    if (beforeIsAncOfAfter) {
      // ff-advance is the common, benign case: someone ran `git pull`, made a
      // commit in another window, or `sd submit` itself advanced HEAD. Opened
      // files still apply against the new HEAD because their working-tree
      // paths are unchanged. We reconcile silently. No stderr noise, no hint
      // to run `sd sync` (which is a network op, not a state refresh).
      drift = "ff-advanced";
      message = null;
    } else if (afterIsAncOfBefore) {
      drift = "ff-rewound";
      message = `soda: HEAD rewound from ${before.substring(0, 7)} to ${headSha.substring(0, 7)}. Opened files may reference a future state. Review with 'sd opened' before submitting.`;
    } else {
      drift = "rewrite";
      message = `soda: HEAD diverged from ${before.substring(0, 7)} to ${headSha.substring(0, 7)} (rewrite or branch switch). Opened-file refs may be stale. Review with 'sd opened' before submitting.`;
    }
  } else if (before && !headSha) {
    drift = "rewrite";
    message = `soda: HEAD is now unborn (was ${before.substring(0, 7)}). Workspace opened files are stale.`;
  }

  await mutateState(workspaceDir, wtName, (s) => {
    s.lastKnownHEAD = headSha;
    s.lastReconcileAt = new Date().toISOString();
  });

  return { drift, before, after: headSha, message };
}
