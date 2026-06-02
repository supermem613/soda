import { readHeadDirect } from "../git/head.js";
import { isAncestor, revListCount } from "../git/plumbing.js";
import { mutateState, readState } from "../sidecar/pending.js";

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
 * zero-spawn — read .git/HEAD via fs and compare to sidecar.state.lastKnownHEAD.
 * If equal we're done. Anything else triggers one or two git spawns to
 * classify the drift and update state.
 *
 * We never silently auto-fix. We only update lastKnownHEAD and emit a warning
 * report that callers may log on stderr.
 */
export async function reconcile(repoId: string, wtName: string, repoRoot: string): Promise<ReconcileReport> {
  const head = readHeadDirect(repoRoot);
  const headSha = head.sha;
  const state = readState(repoId, wtName);
  const before = state.lastKnownHEAD;

  if (before === headSha) {
    // Happy path: zero git spawn. Touch lastReconcileAt only if it's the
    // first call (avoid an extra disk write on every invocation).
    if (!state.lastReconcileAt) {
      await mutateState(repoId, wtName, (s) => {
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
      drift = "ff-advanced";
      const n = revListCount(before, headSha, repoRoot);
      message = `soda: HEAD advanced ${n} commit(s) since last sd invocation. Opened files still apply against new HEAD; run 'sd sync' if you want to refresh.`;
    } else if (afterIsAncOfBefore) {
      drift = "ff-rewound";
      message = `soda: HEAD rewound from ${before.substring(0, 7)} to ${headSha.substring(0, 7)}. Opened files may reference a future state. Resolve manually.`;
    } else {
      drift = "rewrite";
      message = `soda: HEAD diverged from ${before.substring(0, 7)} to ${headSha.substring(0, 7)} (rewrite or branch switch). Opened-file refs may be stale.`;
    }
  } else if (before && !headSha) {
    drift = "rewrite";
    message = `soda: HEAD is now unborn (was ${before.substring(0, 7)}). Sidecar opened files are stale.`;
  }

  await mutateState(repoId, wtName, (s) => {
    s.lastKnownHEAD = headSha;
    s.lastReconcileAt = new Date().toISOString();
  });

  return { drift, before, after: headSha, message };
}
