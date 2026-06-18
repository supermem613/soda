import fs from "node:fs";
import {
  git,
  catBlob,
  hashObjectStdin,
  revParse,
  resolveCommit,
  isAncestor,
} from "./plumbing.js";
import { updateRefCas } from "./refs.js";

/**
 * Divergence reconciler for `sd resolve`. Reconciles a local branch with its
 * upstream by classifying every changed path at the tree level and combining
 * non-overlapping work. Append-only files (the upstream tip extends the merge
 * base, and so does ours) are unioned so neither side's appended lines are
 * lost. Disjoint-path edits are combined directly. A true same-path conflict
 * (both sides changed the same non-append region) aborts loudly and changes
 * nothing.
 *
 * The append-union is the reason this exists: eidos and agent per-turn change
 * logs are append-only stores. git's default working-tree merge treats two
 * concurrent appends as a textual conflict and stalls (REPO_NOT_READY). Tree
 * level union plus a fast-forward compare-and-swap push removes that friction
 * without ever entering a working-tree merge.
 *
 * INVARIANT: this never touches the working tree or .git/index. All staging
 * happens through a caller-supplied scratch index (GIT_INDEX_FILE). Refs are
 * only advanced after a winning push, so an abort leaves every ref untouched.
 * The working tree is refreshed separately by `sd sync`.
 */

export type ResolveErrorCode =
  | "no-upstream"
  | "fetch-failed"
  | "push-failed"
  | "unrelated-histories"
  | "conflict"
  | "exhausted";

export class ResolveError extends Error {
  readonly code: ResolveErrorCode;
  readonly paths: string[];

  constructor(code: ResolveErrorCode, message: string, paths: string[] = []) {
    super(message);
    this.name = "ResolveError";
    this.code = code;
    this.paths = paths;
  }
}

export type ResolveStatus =
  | "up-to-date"
  | "published"
  | "already-ahead"
  | "fast-forward"
  | "reconciled";

export interface ResolveOutcome {
  status: ResolveStatus;
  branch: string;
  remote: string;
  upstreamLabel: string;
  /** Branch tip after the resolve (local ref value). */
  newSha: string;
  /** Upstream tip observed during the resolve. */
  upstreamTip: string | null;
  pushed: boolean;
  attempts: number;
  unionedPaths: string[];
  oursOnlyPaths: string[];
  theirsOnlyPaths: string[];
}

export interface ResolveOptions {
  repoRoot: string;
  branch: string;
  remote?: string;
  /** When false, reconcile against an existing local ref instead of fetching. */
  fetch?: boolean;
  /** Ref to read the upstream tip from when fetch is false (default <remote>/<branch>). */
  upstreamRef?: string;
  /** Absolute path to a scratch index file owned by the caller. */
  scratchIndex: string;
  maxAttempts?: number;
  deadlineMs?: number;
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

export async function resolveBranch(opts: ResolveOptions): Promise<ResolveOutcome> {
  const remote = opts.remote ?? "origin";
  const branch = opts.branch;
  const cwd = opts.repoRoot;
  const doFetch = opts.fetch ?? true;
  const upstreamLabel = opts.upstreamRef ?? `${remote}/${branch}`;
  const localRef = `refs/heads/${branch}`;
  const maxAttempts = opts.maxAttempts ?? 50;
  const deadlineMs = opts.deadlineMs ?? 60_000;
  const startedAt = Date.now();

  let attempts = 0;
  for (;;) {
    attempts += 1;
    if (attempts > maxAttempts || Date.now() - startedAt > deadlineMs) {
      throw new ResolveError(
        "exhausted",
        `sd resolve: could not converge with ${upstreamLabel} after ${attempts - 1} attempt(s).`,
      );
    }
    if (attempts > 1) {
      await sleep(backoffMs(attempts));
    }

    const theirs = learnUpstreamTip(doFetch, remote, branch, upstreamLabel, cwd);

    const ours = revParse(localRef, cwd);
    if (!ours) {
      throw new ResolveError("no-upstream", `sd resolve: local branch ${branch} has no commits.`);
    }

    // Upstream branch does not exist yet: publish ours as the first version.
    if (theirs === null) {
      const pr = pushFf(remote, ours, branch, cwd);
      if (pr.kind === "ok") {
        return outcome("published", branch, remote, upstreamLabel, ours, null, true, attempts);
      }
      if (pr.kind === "retry") {
        continue;
      }
      throw new ResolveError("push-failed", pushFailedMessage(remote, branch, pr.stderr));
    }

    if (ours === theirs) {
      return outcome("up-to-date", branch, remote, upstreamLabel, ours, theirs, false, attempts);
    }

    // ours already contains theirs: nothing to reconcile, just publish.
    if (isAncestor(theirs, ours, cwd)) {
      const pr = pushFf(remote, ours, branch, cwd);
      if (pr.kind === "ok") {
        return outcome("already-ahead", branch, remote, upstreamLabel, ours, theirs, true, attempts);
      }
      if (pr.kind === "retry") {
        continue;
      }
      throw new ResolveError("push-failed", pushFailedMessage(remote, branch, pr.stderr));
    }

    // We are strictly behind: fast-forward the local ref. The remote already
    // has these commits so there is nothing to push.
    if (isAncestor(ours, theirs, cwd)) {
      try {
        updateRefCas(localRef, theirs, ours, cwd);
      } catch {
        continue;
      }
      return outcome("fast-forward", branch, remote, upstreamLabel, theirs, theirs, false, attempts);
    }

    // Genuine divergence: classify and combine.
    const base = mergeBase(ours, theirs, cwd);
    if (!base) {
      throw new ResolveError(
        "unrelated-histories",
        `sd resolve: ${branch} and ${upstreamLabel} have no common ancestor.`,
      );
    }

    const plan = planReconcile(
      lsTreeBlobs(base, cwd),
      lsTreeBlobs(ours, cwd),
      lsTreeBlobs(theirs, cwd),
      cwd,
    );
    if (plan.conflicts.length > 0) {
      throw new ResolveError(
        "conflict",
        `sd resolve: aborting on ${plan.conflicts.length} conflicting path(s).`,
        plan.conflicts,
      );
    }

    const merged = buildMerged(plan, {
      theirs,
      ours,
      branch,
      upstreamLabel,
      scratchIndex: opts.scratchIndex,
      cwd,
    });

    // Publish first. The remote ref is the real compare-and-swap: a fast-
    // forward-only push lands the merge only if the upstream is still theirs.
    // The local ref is advanced only after the push wins, so a rejected push
    // or an abort leaves every ref untouched.
    const pr = pushFf(remote, merged, branch, cwd);
    if (pr.kind === "retry") {
      continue;
    }
    if (pr.kind !== "ok") {
      throw new ResolveError("push-failed", pushFailedMessage(remote, branch, pr.stderr));
    }
    try {
      updateRefCas(localRef, merged, ours, cwd);
    } catch {
      // Remote already carries the merge. A failed local advance only means
      // another local process advanced first. The data is durable regardless.
    }
    return outcome(
      "reconciled",
      branch,
      remote,
      upstreamLabel,
      merged,
      theirs,
      true,
      attempts,
      plan,
    );
  }
}

function learnUpstreamTip(
  doFetch: boolean,
  remote: string,
  branch: string,
  upstreamLabel: string,
  cwd: string,
): string | null {
  if (!doFetch) {
    return resolveCommit(upstreamLabel, cwd);
  }
  const fr = git(["fetch", "--quiet", remote, branch], { cwd });
  if (fr.status === 0) {
    return resolveCommit("FETCH_HEAD", cwd);
  }
  // A missing upstream branch is a publish case, not a fetch failure.
  if (/couldn't find remote ref|no such ref|not our ref|matches more than one/i.test(fr.stderr)) {
    return null;
  }
  throw new ResolveError(
    "fetch-failed",
    fr.stderr.trim() || `sd resolve: git fetch ${remote} ${branch} failed.`,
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
function pushFf(remote: string, sha: string, branch: string, cwd: string): PushAttempt {
  const r = git(["push", remote, `${sha}:refs/heads/${branch}`], { cwd });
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

function pushFailedMessage(remote: string, branch: string, stderr: string): string {
  const detail = stderr.trim();
  const base = `sd resolve: push to ${remote}/${branch} was rejected`;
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

interface BuildMergedArgs {
  theirs: string;
  ours: string;
  branch: string;
  upstreamLabel: string;
  scratchIndex: string;
  cwd: string;
}

function buildMerged(plan: ReconcilePlan, args: BuildMergedArgs): string {
  const { theirs, ours, branch, upstreamLabel, scratchIndex, cwd } = args;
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
    ["commit-tree", tree, "-p", theirs, "-p", ours, "-m", `sd resolve: reconcile ${branch} with ${upstreamLabel}`],
    { cwd },
  );
  if (ct.status !== 0) {
    throw new Error(`git commit-tree failed: ${ct.stderr.trim()}`);
  }
  return ct.stdout.trim();
}

function outcome(
  status: ResolveStatus,
  branch: string,
  remote: string,
  upstreamLabel: string,
  newSha: string,
  upstreamTip: string | null,
  pushed: boolean,
  attempts: number,
  plan?: ReconcilePlan,
): ResolveOutcome {
  return {
    status,
    branch,
    remote,
    upstreamLabel,
    newSha,
    upstreamTip,
    pushed,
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
