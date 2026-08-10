import { fs } from "../platform/hostFs.js";
import {
  git,
  gitAsync,
  catBlob,
  blobSize,
  hashObjectStdin,
  revParse,
  resolveCommit,
  isAncestor,
  revListCount,
} from "./plumbing.js";
import { mergeTips } from "../merge/mergeTips.js";
import { isOversizedConflictSide } from "../merge/oversizedConflict.js";
import type { ProgressEvent } from "../cli/progress.js";

/**
 * Divergence reconciler shared by `sd pull` and `sd sync`. Reconciles a local
 * branch with its upstream by classifying every changed path at the tree level
 * and combining non-overlapping work. Append-only files (the upstream tip
 * extends the merge base, and so does ours) are unioned so neither side's
 * appended lines are lost. Disjoint-path edits are combined directly. A true
 * same-path conflict (both sides changed the same non-append region) aborts
 * loudly and changes nothing.
 *
 * The append-union is the reason this exists: eidos and agent per-turn change
 * logs are append-only stores. git's default working-tree merge treats two
 * concurrent appends as a textual conflict and stalls (REPO_NOT_READY). Tree
 * level union plus a fast-forward compare-and-swap push removes that friction.
 * True same-path conflicts are surfaced to the command layer with both tips so
 * soda can record a guided conflict transaction instead of falling back to
 * manual reconciliation.
 *
 * Two callers, one engine:
 *   - `sd pull`  (publish=false): reconcile inbound and fast-forward the local
 *     branch and working tree to the reconciled tip. Never pushes.
 *   - `sd sync`  (publish=true): the pull reconcile plus a fast-forward
 *     compare-and-swap push, retried under contention so concurrent appenders
 *     all land. `sd push` publishes a tip that is already reconciled.
 *
 * The merged commit object is always built through a caller-supplied scratch
 * index (GIT_INDEX_FILE) so the union never enters a working-tree merge. The
 * branch ref and working tree advance only after the publish wins (when
 * publishing) and only by a fast-forward, so an abort or a rejected push
 * leaves both untouched. The fast-forward step is the same `git merge
 * --ff-only` primitive the workspace refresh always used.
 */

export type ReconcileErrorCode =
  | "no-upstream"
  | "fetch-failed"
  | "push-failed"
  | "unrelated-histories"
  | "conflict"
  | "worktree-blocked"
  | "exhausted";

export class ReconcileError extends Error {
  readonly code: ReconcileErrorCode;
  readonly paths: string[];
  readonly ours?: string;
  readonly theirs?: string;
  readonly base?: string;

  constructor(
    code: ReconcileErrorCode,
    message: string,
    paths: string[] = [],
    details: { ours?: string; theirs?: string; base?: string } = {},
  ) {
    super(message);
    this.name = "ReconcileError";
    this.code = code;
    this.paths = paths;
    this.ours = details.ours;
    this.theirs = details.theirs;
    this.base = details.base;
  }
}

export type ReconcileStatus =
  | "up-to-date"
  | "published"
  | "already-ahead"
  | "ahead"
  | "fast-forward"
  | "reconciled";

export interface ReconcileOutcome {
  status: ReconcileStatus;
  branch: string;
  remote: string;
  upstreamLabel: string;
  /** Branch tip after the reconcile (local ref value). */
  newSha: string;
  /** Upstream tip observed during the reconcile. */
  upstreamTip: string | null;
  pushed: boolean;
  /** Whether the working tree was advanced to the reconciled tip. */
  worktreeUpdated: boolean;
  attempts: number;
  unionedPaths: string[];
  oursOnlyPaths: string[];
  theirsOnlyPaths: string[];
}

export interface ReconcileOptions {
  repoRoot: string;
  branch: string;
  remote?: string;
  /** Local ref whose immutable tip is reconciled (default refs/heads/<branch>). */
  localRef?: string;
  /**
   * Advance a non-branch workspace after reconciliation wins. The callback must
   * move both the worktree and `localRef` from `previousSha` to `nextSha`.
   */
  advanceLocal?: (nextSha: string, previousSha: string) => void;
  /** When false, reconcile against an existing local ref instead of fetching. */
  fetch?: boolean;
  /** Ref to read the upstream tip from when fetch is false (default <remote>/<branch>). */
  upstreamRef?: string;
  /** Absolute path to a scratch index file owned by the caller. */
  scratchIndex: string;
  /** Publish the reconciled tip to the remote with a fast-forward push. */
  publish: boolean;
  /** Discard conflicting local changes when advancing the working tree. */
  force?: boolean;
  /** Command name used in user-facing messages ("sync" or "pull"). */
  commandLabel?: string;
  /**
   * Called immediately before the working tree is advanced, and only on the
   * paths that actually move it (fast-forward and reconciled). Lets the command
   * layer refuse to clobber opened files without blocking the ahead, already
   * ahead, published, or up-to-date paths that never touch the working tree.
   */
  worktreeGuard?: () => void;
  onProgress?: (event: ProgressEvent) => void;
  maxAttempts?: number;
  deadlineMs?: number;
}

export type FetchResult =
  | { kind: "ok"; tip: string | null }
  | { kind: "missing" }
  | { kind: "fatal"; stderr: string };

/**
 * Fetch one upstream branch and classify the result. A missing remote branch is
 * a publish case, not a failure, so it is reported as "missing" rather than
 * "fatal". Every other nonzero fetch (an unknown remote, an auth failure, a
 * network error) is "fatal" so callers never mistake it for "up to date".
 */
export function fetchUpstream(remote: string, branch: string, cwd: string): FetchResult {
  const fr = git(["fetch", "--quiet", remote, branch], { cwd });
  return classifyFetchResult(fr, cwd);
}

export async function fetchUpstreamAsync(remote: string, branch: string, cwd: string): Promise<FetchResult> {
  const fr = await gitAsync(["fetch", "--quiet", remote, branch], { cwd });
  return classifyFetchResult(fr, cwd);
}

function classifyFetchResult(fr: { status: number; stderr: string }, cwd: string): FetchResult {
  if (fr.status === 0) {
    return { kind: "ok", tip: resolveCommit("FETCH_HEAD", cwd) };
  }
  if (/couldn't find remote ref|no such ref|not our ref|matches more than one/i.test(fr.stderr)) {
    return { kind: "missing" };
  }
  return { kind: "fatal", stderr: fr.stderr };
}

interface TreeEntry {
  mode: string;
  sha: string;
}

interface ApplyOurs {
  path: string;
  entry: TreeEntry | null;
}

interface UnionEntry {
  path: string;
  content: Buffer;
  mode: string;
}

interface ReconcilePlan {
  applyOurs: ApplyOurs[];
  unioned: UnionEntry[];
  oursOnlyPaths: string[];
  theirsOnlyPaths: string[];
  unionedPaths: string[];
  conflicts: string[];
}

export interface ReconcileInspection {
  current: string;
  incoming: string;
  mergeBase: string | null;
  ahead: number;
  behind: number;
  unionedPaths: string[];
  oursOnlyPaths: string[];
  theirsOnlyPaths: string[];
  conflictPaths: string[];
}

export function inspectReconcilePlan(repoRoot: string, ours: string, theirs: string): ReconcileInspection {
  const mergeBaseSha = mergeBase(ours, theirs, repoRoot);
  const inspection: ReconcileInspection = {
    current: ours,
    incoming: theirs,
    mergeBase: mergeBaseSha,
    ahead: revListCount(theirs, ours, repoRoot),
    behind: revListCount(ours, theirs, repoRoot),
    unionedPaths: [],
    oursOnlyPaths: [],
    theirsOnlyPaths: [],
    conflictPaths: [],
  };
  if (!mergeBaseSha) {
    return inspection;
  }
  const plan = planReconcile(
    lsTreeBlobs(mergeBaseSha, repoRoot),
    lsTreeBlobs(ours, repoRoot),
    lsTreeBlobs(theirs, repoRoot),
    repoRoot,
  );
  inspection.unionedPaths = plan.unionedPaths;
  inspection.oursOnlyPaths = plan.oursOnlyPaths;
  inspection.theirsOnlyPaths = plan.theirsOnlyPaths;
  inspection.conflictPaths = plan.conflicts;
  return inspection;
}
 
function emitProgress(
  onProgress: ((event: ProgressEvent) => void) | undefined,
  command: string,
  phase: ProgressEvent["phase"],
  message: string,
  details: Pick<ProgressEvent, "fraction" | "current" | "total" | "attempt"> = {},
): void {
  onProgress?.({ command, phase, message, ...details });
}
 
export async function reconcileBranch(opts: ReconcileOptions): Promise<ReconcileOutcome> {
  const remote = opts.remote ?? "origin";
  const branch = opts.branch;
  const cwd = opts.repoRoot;
  const doFetch = opts.fetch ?? true;
  const publish = opts.publish;
  const force = opts.force ?? false;
  const label = opts.commandLabel ?? "sync";
  const upstreamLabel = opts.upstreamRef ?? `${remote}/${branch}`;
  const localRef = opts.localRef ?? `refs/heads/${branch}`;
  const maxAttempts = opts.maxAttempts ?? 50;
  const deadlineMs = opts.deadlineMs ?? 60_000;
  const startedAt = Date.now();

  let attempts = 0;
  const ours = revParse(localRef, cwd);
  if (!ours) {
    throw new ReconcileError("no-upstream", `sd ${label}: local branch ${branch} has no commits.`);
  }
  // The local tip and every git tree are immutable for a given sha, and the retry loop never advances the local ref until it returns. Read the tip once here and memoize ls-tree results by sha so a CAS-retry storm does not re-read the same trees each attempt.
  const treeCache = new Map<string, Map<string, TreeEntry>>();
  const lsTreeBlobsCached = (sha: string): Map<string, TreeEntry> => {
    const cached = treeCache.get(sha);
    if (cached) {
      return cached;
    }
    const map = lsTreeBlobs(sha, cwd);
    treeCache.set(sha, map);
    return map;
  };
  for (;;) {
    attempts += 1;
    const emit = (
      phase: ProgressEvent["phase"],
      message: string,
      details: Pick<ProgressEvent, "fraction" | "current" | "total" | "attempt"> = {},
    ): void => {
      emitProgress(opts.onProgress, label, phase, message, { attempt: attempts, ...details });
    };
    if (attempts > maxAttempts || Date.now() - startedAt > deadlineMs) {
      throw new ReconcileError(
        "exhausted",
        `sd ${label}: could not converge with ${upstreamLabel} after ${attempts - 1} attempt(s).`,
      );
    }
    if (attempts > 1) {
      emit("retry", "retrying after remote contention");
      await sleep(backoffMs(attempts));
    }

    emit("fetch", `fetching ${upstreamLabel}`);
    const theirs = await learnUpstreamTip(doFetch, remote, branch, upstreamLabel, cwd, label);

    emit("classify", `comparing local branch with ${upstreamLabel}`);

    // Upstream branch does not exist yet: publish ours as the first version,
    // or report that we are ahead when only reconciling inbound.
    if (theirs === null) {
      if (!publish) {
        return outcome("ahead", branch, remote, upstreamLabel, ours, null, false, false, attempts);
      }
      emit("push", `publishing to ${remote}/${branch}`);
      const pr = await pushFfAsync(remote, ours, branch, cwd);
      if (pr.kind === "ok") {
        return outcome("published", branch, remote, upstreamLabel, ours, null, true, false, attempts);
      }
      if (pr.kind === "retry") {
        emit("retry", "remote advanced, retrying");
        continue;
      }
      throw new ReconcileError("push-failed", pushFailedMessage(label, remote, branch, pr.stderr));
    }

    if (ours === theirs) {
      return outcome("up-to-date", branch, remote, upstreamLabel, ours, theirs, false, false, attempts);
    }

    // ours already contains theirs: nothing to reconcile. Publish when syncing,
    // otherwise report that we are ahead so the user knows to push.
    if (isAncestor(theirs, ours, cwd)) {
      if (!publish) {
        return outcome("ahead", branch, remote, upstreamLabel, ours, theirs, false, false, attempts);
      }
      emit("push", `publishing to ${remote}/${branch}`);
      const pr = await pushFfAsync(remote, ours, branch, cwd);
      if (pr.kind === "ok") {
        return outcome("already-ahead", branch, remote, upstreamLabel, ours, theirs, true, false, attempts);
      }
      if (pr.kind === "retry") {
        emit("retry", "remote advanced, retrying");
        continue;
      }
      throw new ReconcileError("push-failed", pushFailedMessage(label, remote, branch, pr.stderr));
    }

    // We are strictly behind: fast-forward the working tree and local ref to
    // the upstream tip. The remote already has these commits, so nothing is
    // pushed.
    if (isAncestor(ours, theirs, cwd)) {
      opts.worktreeGuard?.();
      emit("worktree", "updating working tree");
      if (opts.advanceLocal) {
        opts.advanceLocal(theirs, ours);
      } else {
        applyToWorktree(theirs, force, cwd, label);
      }
      return outcome("fast-forward", branch, remote, upstreamLabel, theirs, theirs, false, true, attempts);
    }
 
    // Genuine divergence: classify and combine.
    const base = mergeBase(ours, theirs, cwd);
    if (!base) {
      throw new ReconcileError(
        "unrelated-histories",
        `sd ${label}: ${branch} and ${upstreamLabel} have no common ancestor.`,
      );
    }

    const plan = planReconcile(
      lsTreeBlobsCached(base),
      lsTreeBlobsCached(ours),
      lsTreeBlobsCached(theirs),
      cwd,
    );
    if (plan.conflicts.length > 0) {
      throw new ReconcileError(
        "conflict",
        `sd ${label}: aborting on ${plan.conflicts.length} conflicting path(s).`,
        plan.conflicts,
        { ours, theirs, base },
      );
    }
 
    const mergeTotal = plan.unionedPaths.length + plan.oursOnlyPaths.length + plan.theirsOnlyPaths.length;
    emit("merge", "merging changed files", { current: 0, total: mergeTotal, fraction: mergeTotal > 0 ? 0 : 1 });
 
    // This path advances the working tree, so refuse to clobber opened files
    // before publishing or building anything. ahead / already-ahead / published
    // never reach here, so they are never blocked by opened files.
    opts.worktreeGuard?.();

    const merged = buildMerged(plan, {
      theirs,
      ours,
      branch,
      upstreamLabel,
      scratchIndex: opts.scratchIndex,
      cwd,
      label,
    });

    // Publish first when syncing. The remote ref is the real compare-and-swap:
    // a fast-forward-only push lands the merge only if the upstream is still
    // theirs. The local working tree and ref advance only after the push wins,
    // so a rejected push or an abort leaves both untouched.
    if (publish) {
      emit("push", `publishing to ${remote}/${branch}`);
      const pr = await pushFfAsync(remote, merged, branch, cwd);
      if (pr.kind === "retry") {
        emit("retry", "remote advanced, retrying");
        continue;
      }
      if (pr.kind !== "ok") {
        throw new ReconcileError("push-failed", pushFailedMessage(label, remote, branch, pr.stderr));
      }
    }

    // Advance the working tree and local ref to the merged commit. merged
    // descends from ours, so this is a fast-forward of the workspace.
    emit("worktree", "updating working tree");
    if (opts.advanceLocal) {
      opts.advanceLocal(merged, ours);
    } else {
      applyToWorktree(merged, force, cwd, label);
    }
    return outcome(
      "reconciled",
      branch,
      remote,
      upstreamLabel,
      merged,
      theirs,
      publish,
      true,
      attempts,
      plan,
    );
  }
}

/**
 * Fast-forward the working tree and current branch to `target`. `target` must
 * be a descendant of HEAD, which every caller guarantees. With force, discard
 * any conflicting local changes; without it, `git merge --ff-only` refuses to
 * clobber uncommitted edits and surfaces a worktree-blocked error the caller
 * maps to a clear message.
 */
function applyToWorktree(target: string, force: boolean, cwd: string, label: string): void {
  if (force) {
    const r = git(["reset", "--hard", target], { cwd });
    if (r.status !== 0) {
      throw new ReconcileError("worktree-blocked", `sd ${label}: failed to update the working tree: ${r.stderr.trim()}`);
    }
    return;
  }
  const r = git(["merge", "--ff-only", target], { cwd });
  if (r.status !== 0) {
    throw new ReconcileError(
      "worktree-blocked",
      `sd ${label}: cannot update the working tree: ${r.stderr.trim()}`,
    );
  }
}

async function learnUpstreamTip(
  doFetch: boolean,
  remote: string,
  branch: string,
  upstreamLabel: string,
  cwd: string,
  label: string,
): Promise<string | null> {
  if (!doFetch) {
    return resolveCommit(upstreamLabel, cwd);
  }
  const fr = await fetchUpstreamAsync(remote, branch, cwd);
  if (fr.kind === "ok") {
    return fr.tip;
  }
  if (fr.kind === "missing") {
    return null;
  }
  throw new ReconcileError(
    "fetch-failed",
    fr.stderr.trim() || `sd ${label}: git fetch ${remote} ${branch} failed.`,
  );
}

interface PushAttempt {
  kind: "ok" | "retry" | "fatal";
  stderr: string;
}

/**
 * A fast-forward compare-and-swap push. The result tells the reconcile loop
 * whether to retry. We retry ONLY on signals that the remote ref advanced
 * under us or a transient ref lock blocked the update: those converge once we
 * re-fetch and rebuild. Every other failure (auth, a protected branch, a
 * declined pre-receive hook, a policy reject) is permanent. Retrying a
 * permanent reject would burn the attempt budget and then surface a misleading
 * `exhausted` instead of the real remote error, so we classify it fatal and
 * carry the stderr up for the caller to report.
 */
export function pushFf(remote: string, sha: string, branch: string, cwd: string): PushAttempt {
  const r = git(["push", remote, `${sha}:refs/heads/${branch}`], { cwd });
  return classifyPushAttempt(r);
}

export async function pushFfAsync(remote: string, sha: string, branch: string, cwd: string): Promise<PushAttempt> {
  const r = await gitAsync(["push", remote, `${sha}:refs/heads/${branch}`], { cwd });
  return classifyPushAttempt(r);
}

function classifyPushAttempt(r: { status: number; stderr: string }): PushAttempt {
  if (r.status === 0) {
    return { kind: "ok", stderr: "" };
  }
  const s = r.stderr.toLowerCase();
  const contention =
    /\bfetch first\b|non-fast-forward|stale info|cannot lock ref|failed to lock|unable to (?:create|update) ['"]?ref|reference already exists/;
  if (contention.test(s)) {
    return { kind: "retry", stderr: r.stderr };
  }
  return { kind: "fatal", stderr: r.stderr };
}

/**
 * A `--force-with-lease` push for a stream tip that a local rebase rewrote. The
 * lease is pinned to `expectedOld` (the tip soda last published), so the push
 * lands only if the remote branch is still exactly there. If the remote moved
 * past it (someone else committed or tagged on the branch), git refuses with a
 * stale-info error, surfaced as "retry" so the caller can tell the user to pull
 * first. This never blindly clobbers remote work.
 */
export function pushForceWithLease(
  remote: string,
  sha: string,
  branch: string,
  expectedOld: string,
  cwd: string,
): PushAttempt {
  const r = git(
    ["push", `--force-with-lease=refs/heads/${branch}:${expectedOld}`, remote, `${sha}:refs/heads/${branch}`],
    { cwd },
  );
  return classifyLeasePushAttempt(r);
}

export async function pushForceWithLeaseAsync(
  remote: string,
  sha: string,
  branch: string,
  expectedOld: string,
  cwd: string,
): Promise<PushAttempt> {
  const r = await gitAsync(
    ["push", `--force-with-lease=refs/heads/${branch}:${expectedOld}`, remote, `${sha}:refs/heads/${branch}`],
    { cwd },
  );
  return classifyLeasePushAttempt(r);
}

function classifyLeasePushAttempt(r: { status: number; stderr: string }): PushAttempt {
  if (r.status === 0) {
    return { kind: "ok", stderr: "" };
  }
  const s = r.stderr.toLowerCase();
  if (/stale info|fetch first|non-fast-forward|cannot lock ref|failed to lock/.test(s)) {
    return { kind: "retry", stderr: r.stderr };
  }
  return { kind: "fatal", stderr: r.stderr };
}

export function pushFailedMessage(label: string, remote: string, branch: string, stderr: string): string {
  const detail = stderr.trim();
  const base = `sd ${label}: push to ${remote}/${branch} was rejected`;
  return detail ? `${base}: ${detail}` : `${base}.`;
}

function lsTreeBlobs(ref: string, cwd: string): Map<string, TreeEntry> {
  const r = git(["ls-tree", "-r", "-z", ref], { cwd });
  if (r.status !== 0) {
    throw new Error(`git ls-tree ${ref} failed: ${r.stderr.trim()}`);
  }
  const out = new Map<string, TreeEntry>();
  for (const record of r.stdout.split("\0")) {
    if (!record) {
      continue;
    }
    const tab = record.indexOf("\t");
    if (tab < 0) {
      continue;
    }
    const meta = record.slice(0, tab);
    const p = record.slice(tab + 1);
    const m = meta.match(/^(\d+) (\w+) ([0-9a-f]+)$/);
    if (!m || m[2] !== "blob") {
      // Skip submodules and trees: only blobs participate in the union.
      continue;
    }
    out.set(p, { mode: m[1], sha: m[3] });
  }
  return out;
}

function mergeBase(a: string, b: string, cwd: string): string | null {
  const r = git(["merge-base", a, b], { cwd });
  if (r.status !== 0) {
    return null;
  }
  return r.stdout.trim() || null;
}

function planReconcile(
  baseMap: Map<string, TreeEntry>,
  oursMap: Map<string, TreeEntry>,
  theirsMap: Map<string, TreeEntry>,
  cwd: string,
): ReconcilePlan {
  const plan: ReconcilePlan = {
    applyOurs: [],
    unioned: [],
    oursOnlyPaths: [],
    theirsOnlyPaths: [],
    unionedPaths: [],
    conflicts: [],
  };

  const allPaths = new Set<string>([
    ...baseMap.keys(),
    ...oursMap.keys(),
    ...theirsMap.keys(),
  ]);

  for (const p of allPaths) {
    const b = baseMap.get(p) ?? null;
    const o = oursMap.get(p) ?? null;
    const t = theirsMap.get(p) ?? null;

    const changedOurs = (o?.sha ?? null) !== (b?.sha ?? null);
    const changedTheirs = (t?.sha ?? null) !== (b?.sha ?? null);

    if (!changedOurs) {
      // Theirs is the reconcile seed, so a theirs-only change is already present.
      if (changedTheirs) {
        plan.theirsOnlyPaths.push(p);
      }
      continue;
    }

    if (!changedTheirs) {
      plan.applyOurs.push({ path: p, entry: o });
      plan.oursOnlyPaths.push(p);
      continue;
    }

    // Both sides changed this path.
    if (o && t && o.sha === t.sha) {
      // Identical change on both sides; the seed already has it.
      continue;
    }

    const union = tryAppendUnion(b, o, t, cwd);
    if (union) {
      plan.unioned.push({ path: p, content: union, mode: t?.mode ?? o?.mode ?? "100644" });
      plan.unionedPaths.push(p);
      continue;
    }

    const merged = tryCleanMerge(b, o, t, cwd);
    if (merged) {
      plan.unioned.push({ path: p, content: merged.content, mode: merged.mode });
      plan.unionedPaths.push(p);
      continue;
    }

    plan.conflicts.push(p);
  }

  return plan;
}

/**
 * Union of two append-only edits to the same file. Returns the combined
 * content when the merge base is a byte prefix of both ours and theirs (each
 * side only appended), and null otherwise. The result is theirs followed by
 * the suffix ours appended, so every line from both sides survives.
 */
function tryAppendUnion(
  base: TreeEntry | null,
  ours: TreeEntry | null,
  theirs: TreeEntry | null,
  cwd: string,
): Buffer | null {
  if (!base || !ours || !theirs) {
    return null;
  }
  // Size first: a non-append rewrite (compact tip, truncated POR) often shrinks
  // one side. Refuse without loading multi-10MB blobs into memory.
  const baseLen = blobSize(base.sha, cwd);
  const oursLen = blobSize(ours.sha, cwd);
  const theirsLen = blobSize(theirs.sha, cwd);
  if (oursLen < baseLen || theirsLen < baseLen) {
    return null;
  }
  const baseBuf = catBlob(base.sha, cwd);
  const oursBuf = catBlob(ours.sha, cwd);
  const theirsBuf = catBlob(theirs.sha, cwd);
  if (hasNul(baseBuf) || hasNul(oursBuf) || hasNul(theirsBuf)) {
    return null;
  }
  if (!isPrefix(baseBuf, oursBuf) || !isPrefix(baseBuf, theirsBuf)) {
    return null;
  }
  return Buffer.concat([theirsBuf, oursBuf.subarray(baseBuf.length)]);
}

function tryCleanMerge(
  base: TreeEntry | null,
  ours: TreeEntry | null,
  theirs: TreeEntry | null,
  cwd: string,
): { content: Buffer; mode: string } | null {
  if (!base || !ours || !theirs) {
    return null;
  }
  // Oversized sides hang three-way merge and later base64 conflict materialize.
  // Treat as conflict so the outer reconcile can fail out loudly.
  if (
    isOversizedConflictSide(blobSize(base.sha, cwd)) ||
    isOversizedConflictSide(blobSize(ours.sha, cwd)) ||
    isOversizedConflictSide(blobSize(theirs.sha, cwd))
  ) {
    return null;
  }
  const outcome = mergeTips(cwd, {
    base: catBlob(base.sha, cwd),
    ours: catBlob(ours.sha, cwd),
    theirs: catBlob(theirs.sha, cwd),
  });
  if (outcome.kind !== "clean-write") {
    return null;
  }
  return { content: outcome.bytes, mode: theirs.mode ?? ours.mode };
}

interface BuildMergedArgs {
  theirs: string;
  ours: string;
  branch: string;
  upstreamLabel: string;
  scratchIndex: string;
  cwd: string;
  label: string;
}

function buildMerged(plan: ReconcilePlan, args: BuildMergedArgs): string {
  const { theirs, ours, branch, upstreamLabel, scratchIndex, cwd, label } = args;
  if (fs.existsSync(scratchIndex)) {
    fs.rmSync(scratchIndex, { force: true });
  }
  const env = { ...process.env, GIT_INDEX_FILE: scratchIndex };

  const rt = git(["read-tree", theirs], { cwd, env });
  if (rt.status !== 0) {
    throw new Error(`git read-tree ${theirs} failed: ${rt.stderr.trim()}`);
  }

  for (const a of plan.applyOurs) {
    const args =
      a.entry === null
        ? ["update-index", "--force-remove", "--", a.path]
        : ["update-index", "--add", "--cacheinfo", `${a.entry.mode},${a.entry.sha},${a.path}`];
    const u = git(args, { cwd, env });
    if (u.status !== 0) {
      throw new Error(`git update-index failed for ${a.path}: ${u.stderr.trim()}`);
    }
  }

  for (const un of plan.unioned) {
    // Union bytes are composed from stored blobs, so they are already in Git's clean form.
    const blob = hashObjectStdin(un.content, cwd);
    const u = git(["update-index", "--add", "--cacheinfo", `${un.mode},${blob},${un.path}`], {
      cwd,
      env,
    });
    if (u.status !== 0) {
      throw new Error(`git update-index failed for ${un.path}: ${u.stderr.trim()}`);
    }
  }

  const wt = git(["write-tree"], { cwd, env });
  if (wt.status !== 0) {
    throw new Error(`git write-tree failed: ${wt.stderr.trim()}`);
  }
  const tree = wt.stdout.trim();

  const ct = git(
    ["commit-tree", tree, "-p", theirs, "-p", ours, "-m", `sd ${label}: reconcile ${branch} with ${upstreamLabel}`],
    { cwd },
  );
  if (ct.status !== 0) {
    throw new Error(`git commit-tree failed: ${ct.stderr.trim()}`);
  }
  return ct.stdout.trim();
}

function outcome(
  status: ReconcileStatus,
  branch: string,
  remote: string,
  upstreamLabel: string,
  newSha: string,
  upstreamTip: string | null,
  pushed: boolean,
  worktreeUpdated: boolean,
  attempts: number,
  plan?: ReconcilePlan,
): ReconcileOutcome {
  return {
    status,
    branch,
    remote,
    upstreamLabel,
    newSha,
    upstreamTip,
    pushed,
    worktreeUpdated,
    attempts,
    unionedPaths: plan?.unionedPaths ?? [],
    oursOnlyPaths: plan?.oursOnlyPaths ?? [],
    theirsOnlyPaths: plan?.theirsOnlyPaths ?? [],
  };
}

function hasNul(b: Buffer): boolean {
  return b.includes(0);
}

function isPrefix(prefix: Buffer, full: Buffer): boolean {
  return full.length >= prefix.length && full.subarray(0, prefix.length).equals(prefix);
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Short jittered backoff between contention retries. Capped well under a
 * second so a busy ref converges quickly. This is a retry poll under active
 * contention, not a blind wait.
 */
function backoffMs(attempt: number): number {
  const base = Math.min(400, 10 * 2 ** Math.min(attempt, 5));
  return base + Math.floor(Math.random() * base);
}
