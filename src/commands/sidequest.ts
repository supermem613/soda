import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { StructuredResult, structured } from "../domain/StructuredResult.js";
import { runCommand, runGlobalCommand } from "../runtime.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { git, revParse, isAncestor, revListCount } from "../git/plumbing.js";
import { readHeadDirect, worktreeName, mainGitDir } from "../git/head.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import {
  readGlobalSidequests,
  mutateGlobalSidequests,
} from "../workspace/globalSidequests.js";
import { migrateRepoSidequests } from "../sidequest/migrate.js";
import { readConflicts } from "../workspace/conflicts.js";
import { mergeTransactionExists } from "../workspace/mergeTransaction.js";
import { worktreeDir, repoWorkspaceDir } from "../workspace/paths.js";
import { profileSidequestsRoot } from "../config/paths.js";
import { ConfigResolver } from "../config/resolver.js";
import { recordMerge } from "./reconcileShared.js";
import { finalizeMerge } from "./submit.js";
import { DEFAULT_STREAM, isValidPendingClName } from "../domain/types.js";
import type { SdGlobalOpts, SideRef, SidequestEntry } from "../domain/types.js";
import type { SdContext, GlobalCtx } from "../context.js";

/**
 * sd sidequest [<op>] [<name>] — a native, disposable worktree bound 1:1 to a
 * stream. A sidequest is an isolated unit of work an agent STARTS, then FINISHES
 * (folds back into the origin LOCAL repo, no remote) or ABANDONS (discards).
 *
 *   sd sidequest start <name>    fork a stream off the current state and check it
 *                                out as a linked git worktree (no caller switch).
 *   sd sidequest                 list sidequests (the bare form).
 *   sd sidequest finish [<name>] merge the sidequest stream back into its origin
 *                                stream/branch as a 2-parent commit, then prune.
 *                                With no name, finish the lone sidequest of the
 *                                current worktree.
 *   sd sidequest abandon <name>  remove a sidequest without finishing (-f forces).
 *   sd sidequest path <name>     print the sidequest's worktree absolute path.
 *
 * Sidequests live in ONE global registry (`~/.sd/sidequests.json`) keyed by a
 * globally-unique name, each carrying a `repoRoot` backlink. `start`/`finish` are
 * repo-bound (they fork/fold the current line, so they build a full repo context);
 * `list`/`path`/`abandon` run from ANYWHERE, resolving each entry's repo from its
 * backlink, so they never require the cwd to be inside a repo.
 */
export function registerSidequest(globals: SdGlobalOpts) {
  return async (op: string | undefined, name: string | undefined, cmdOpts: { root?: string; f?: boolean }) => {
    const verb = op ?? "list";
    if (verb === "start" || verb === "finish") {
      return runCommand("sidequest", globals, async (ctx) => {
        await migrateRepoSidequests(ctx.repoRoot, ctx.workspaceDir);
        if (verb === "start") {
          requireName(verb, name);
          return startSidequest(ctx, name!, cmdOpts.root);
        }
        return finishSidequest(ctx, name);
      });
    }
    return runGlobalCommand("sidequest", globals, async (gctx) => {
      if (gctx.repoRoot) {
        await migrateRepoSidequests(gctx.repoRoot, repoWorkspaceDir(gctx.repoRoot));
      }
      switch (verb) {
        case "list":
          return listSidequests(gctx);
        case "abandon":
          requireName(verb, name);
          return abandonSidequest(name!, Boolean(cmdOpts.f));
        case "path":
          requireName(verb, name);
          return pathSidequest(name!);
        default:
          throw new SodaError({
            sdMessage: `soda: unknown 'sd sidequest' subcommand '${verb}'.`,
            hint: "Use: sd sidequest start <name> | sd sidequest | sd sidequest finish [<name>] | sd sidequest abandon <name> | sd sidequest path <name>.",
          });
      }
    });
  };
}

function requireName(verb: string, name: string | undefined): void {
  if (!name) {
    throw new SodaError({ sdMessage: `soda: 'sd sidequest ${verb}' needs a sidequest name.` });
  }
}

/** The main repo root (parent of the common `.git`) — the stable repo identity. */
function mainRepoRootOf(repoRoot: string): string {
  return path.dirname(mainGitDir(repoRoot));
}

/**
 * Default sidequest location when neither --root nor `sidequest.root` is set: the
 * global well-known root `~/.sd/sidequests/<name>`. Flat and name-keyed so a
 * sidequest is never a checkout nested inside a worktree and its name is globally
 * unique by construction.
 */
function sidequestRoot(ctx: SdContext, rootOpt: string | undefined): string {
  if (rootOpt) {
    return path.resolve(rootOpt);
  }
  const configured = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir }).resolve("sidequest.root");
  return configured ? path.resolve(configured.value) : profileSidequestsRoot();
}

async function startSidequest(ctx: SdContext, name: string, rootOpt: string | undefined): Promise<ResultSet> {
  if (!isValidPendingClName(name)) {
    throw invalidPendingClName(name);
  }
  if (name === DEFAULT_STREAM) {
    throw new SodaError({ sdMessage: "soda: 'default' is reserved; choose another sidequest name." });
  }
  const streams = readStreams(ctx.workspaceDir);
  if (streams.streams[name]) {
    throw new SodaError({
      sdMessage: `soda: a stream named ${name} already exists.`,
      hint: "Choose a different sidequest name.",
    });
  }
  // Names are GLOBALLY unique: a sidequest is addressable from any repo by name.
  if (readGlobalSidequests().sidequests[name]) {
    throw new SodaError({
      sdMessage: `soda: a sidequest named ${name} already exists.`,
      hint: "Sidequest names are global; 'sd sidequest' lists them. Choose another name.",
    });
  }

  const head = readHeadDirect(ctx.repoRoot);
  if (!head.sha) {
    throw new SodaError({ sdMessage: "soda: cannot start a sidequest on an unborn HEAD." });
  }
  const baseSha = head.sha;
  const originStream = currentStream(streams, ctx.wtName);
  // The ref the origin line is measured against for drift and folded back into.
  // On the default stream that is the attached branch; on a named stream it is
  // the stream ref.
  const originRef =
    originStream === DEFAULT_STREAM
      ? head.ref ?? `refs/sd/streams/${originStream}`
      : `refs/sd/streams/${originStream}`;

  const root = sidequestRoot(ctx, rootOpt);
  const sqPath = path.join(root, name);
  if (fs.existsSync(sqPath)) {
    throw new SodaError({
      sdMessage: `soda: sidequest path already exists: ${sqPath}.`,
      hint: "Remove it or choose another name / --root.",
    });
  }
  fs.mkdirSync(root, { recursive: true });

  // Mint the stream ref at the fork point WITHOUT switching the origin worktree.
  const mk = git(["update-ref", `refs/sd/streams/${name}`, baseSha], { cwd: ctx.repoRoot });
  if (mk.status !== 0) {
    throw new SodaError({ sdMessage: `soda: failed to create stream ref: ${mk.stderr.trim()}` });
  }

  // Add the linked worktree, detached at the stream tip. --detach is required so
  // two worktrees never share a branch checkout.
  const add = git(["worktree", "add", "--detach", sqPath, `refs/sd/streams/${name}`], { cwd: ctx.repoRoot });
  if (add.status !== 0) {
    git(["update-ref", "-d", `refs/sd/streams/${name}`, baseSha], { cwd: ctx.repoRoot });
    throw new SodaError({ sdMessage: `soda: failed to add sidequest worktree: ${add.stderr.trim()}` });
  }
  const wtName = worktreeName(sqPath);
  const createdAt = new Date().toISOString();

  await mutateStreams(ctx.workspaceDir, (s) => {
    if (!s.streams[name]) {
      s.streams[name] = { name, createdAt, tip: baseSha };
    }
    // Pin the sidequest worktree onto its stream so sd run inside it is on <name>.
    s.current[wtName] = name;
  });
  const entry: SidequestEntry = {
    name,
    path: sqPath,
    wtName,
    originWtName: ctx.wtName,
    repoRoot: mainRepoRootOf(ctx.repoRoot),
    stream: name,
    originStream,
    originRef,
    baseSha,
    state: "active",
    createdAt,
  };
  // Re-check global uniqueness UNDER THE LOCK, not just at the early read above:
  // two concurrent starts can both pass the unlocked check, so the authoritative
  // decision happens here while the registry is held. The loser rolls back every
  // artifact it created so a lost race never leaves orphaned worktree/stream state.
  let lostRace = false;
  await mutateGlobalSidequests(undefined, (s) => {
    if (s.sidequests[name]) {
      lostRace = true;
      return;
    }
    s.sidequests[name] = entry;
  });
  if (lostRace) {
    git(["worktree", "remove", "--force", sqPath], { cwd: ctx.repoRoot });
    git(["update-ref", "-d", `refs/sd/streams/${name}`], { cwd: ctx.repoRoot });
    await mutateStreams(ctx.workspaceDir, (s) => {
      delete s.current[wtName];
      delete s.streams[name];
    });
    throw new SodaError({
      sdMessage: `soda: a sidequest named ${name} already exists.`,
      hint: "Sidequest names are global; 'sd sidequest' lists them. Choose another name.",
    });
  }

  const rs = new ResultSet("sidequest");
  rs.addRecord(
    [
      { tag: "name", value: name },
      { tag: "path", value: sqPath },
      { tag: "stream", value: name },
      { tag: "originStream", value: originStream },
      { tag: "base", value: baseSha },
      { tag: "status", value: "started" },
    ],
    `Started sidequest ${name} at ${sqPath}.`,
  );
  return rs;
}

/** Commits the origin gained since a sidequest's fork point (drift indicator). */
function originAhead(entry: SidequestEntry): number {
  try {
    const originTip = revParse(entry.originRef, entry.repoRoot);
    if (!originTip) {
      return 0;
    }
    return revListCount(entry.baseSha, originTip, entry.repoRoot);
  } catch {
    return 0;
  }
}

function safeStreamTip(entry: SidequestEntry): string | null {
  try {
    return revParse(`refs/sd/streams/${entry.stream}`, entry.repoRoot);
  } catch {
    return null;
  }
}

function listSidequests(gctx: GlobalCtx): ResultSet {
  const registry = readGlobalSidequests();
  // Inside a repo, scope to that repo (the behavior in-repo callers expect);
  // outside any repo, list every sidequest across every repo.
  const all = Object.values(registry.sidequests);
  const scoped = gctx.mainRepoRoot ? all.filter((e) => e.repoRoot === gctx.mainRepoRoot) : all;
  const rs = new ResultSet("sidequest");
  for (const e of scoped.sort((a, b) => a.name.localeCompare(b.name))) {
    rs.addRecord(
      [
        { tag: "name", value: e.name },
        { tag: "path", value: e.path },
        { tag: "stream", value: e.stream },
        { tag: "originStream", value: e.originStream },
        { tag: "state", value: e.state },
        { tag: "tip", value: safeStreamTip(e) },
        { tag: "originAhead", value: originAhead(e) },
        { tag: "repoRoot", value: e.repoRoot },
      ],
      `${e.name} -> ${e.path}`,
    );
  }
  return rs;
}

function pathSidequest(name: string): ResultSet {
  const entry = readGlobalSidequests().sidequests[name];
  if (!entry) {
    throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
  }
  const rs = new ResultSet("sidequest");
  rs.addRecord(
    [
      { tag: "name", value: entry.name },
      { tag: "path", value: entry.path },
      { tag: "state", value: entry.state },
    ],
    entry.path,
  );
  return rs;
}

/** Resolve the sidequest a nameless `finish` targets: the lone one for this worktree. */
function resolveFinishTarget(ctx: SdContext, name: string | undefined): SidequestEntry {
  const registry = readGlobalSidequests();
  const here = mainRepoRootOf(ctx.repoRoot);
  if (name) {
    const entry = registry.sidequests[name];
    if (!entry || entry.repoRoot !== here) {
      throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
    }
    return entry;
  }
  const mine = Object.values(registry.sidequests).filter(
    (e) => e.repoRoot === here && e.originWtName === ctx.wtName,
  );
  if (mine.length === 1) {
    return mine[0];
  }
  if (mine.length === 0) {
    throw new SodaError({
      sdMessage: "soda: no sidequest of this worktree to finish.",
      hint: "Start one with 'sd sidequest start <name>', or name the sidequest to finish.",
    });
  }
  throw new SodaError({
    sdMessage: `soda: ${mine.length} sidequests of this worktree; name the one to finish.`,
    hint: `Run 'sd sidequest finish <name>'. 'sd sidequest' lists them.`,
  });
}

async function finishSidequest(ctx: SdContext, name: string | undefined): Promise<StructuredResult> {
  const entry = resolveFinishTarget(ctx, name);

  // Finish folds INTO the origin and prunes the sidequest, so it must run from
  // the origin worktree. Running it from inside the sidequest would self-prune
  // the worktree you stand in without folding back; running it from an unrelated
  // worktree would fold into the wrong line of work.
  if (ctx.wtName === entry.wtName) {
    throw new SodaError({
      sdMessage: `soda: run 'sd sidequest finish ${entry.name}' from the origin worktree, not from inside the sidequest.`,
      hint: "cd to the repo the sidequest was started from, then finish it.",
    });
  }
  if (ctx.wtName !== entry.originWtName) {
    throw new SodaError({
      sdMessage: `soda: 'sd sidequest finish ${entry.name}' must run from the worktree that started the sidequest.`,
      hint: "Finish it from its origin worktree so it folds back into the right line of work.",
    });
  }

  // Sidequest-side safety: never finish over unfinished work in the sidequest,
  // or its uncommitted state would be silently lost when the sidequest is pruned.
  assertSidequestClean(entry, "finish");

  const theirs = revParse(`refs/sd/streams/${entry.stream}`, ctx.repoRoot);
  if (!theirs) {
    throw new SodaError({ sdMessage: `soda: sidequest stream ${entry.stream} has no commits.` });
  }
  const ours = revParse("HEAD", ctx.repoRoot);
  if (!ours) {
    throw new SodaError({ sdMessage: "soda: the origin worktree has no commits to finish into." });
  }

  const streams = readStreams(ctx.workspaceDir);
  const originStream = currentStream(streams, ctx.wtName);
  const head = readHeadDirect(ctx.repoRoot);

  // The sidequest folds back into the line it was STARTED on (its recorded
  // origin), not whatever line the origin worktree happens to be on now. If the
  // worktree was switched to a different stream (or branch) since start, refuse:
  // folding into the current line would merge into the wrong line of work, and
  // the merge writes into this worktree which is no longer on the origin line.
  const originMoved =
    originStream !== entry.originStream ||
    (originStream === DEFAULT_STREAM && head.ref !== null && head.ref !== entry.originRef);
  if (originMoved) {
    throw new SodaError({
      sdMessage: `soda: the origin worktree has moved off the line sidequest ${entry.name} started on (${entry.originStream}).`,
      hint: `Switch back with 'sd stream ${entry.originStream}' before finishing it.`,
    });
  }

  // Nothing to fold: the origin already contains the sidequest tip.
  if (theirs === ours || isAncestor(theirs, ours, ctx.repoRoot)) {
    const pruned = await pruneSidequest(entry, { leaseTip: theirs, force: false });
    return finishResult(entry.name, ours, null, pruned);
  }

  let targetRef: string;
  let currentRef: SideRef;
  if (originStream === DEFAULT_STREAM) {
    if (!head.ref) {
      throw new SodaError({
        sdMessage: "soda: the origin worktree is on a detached HEAD, not the default branch.",
        hint: "Finish from the worktree the sidequest was started from.",
      });
    }
    targetRef = head.ref;
    const branch = head.ref.replace(/^refs\/heads\//, "");
    currentRef = { ref: branch, name: branch, kind: "branch", location: "local", current: true, commit: ours };
  } else {
    targetRef = `refs/sd/streams/${originStream}`;
    currentRef = { ref: originStream, name: `stream ${originStream}`, kind: "stream", location: "local", current: true, commit: ours };
  }
  const otherRef: SideRef = {
    ref: entry.stream,
    name: `sidequest ${entry.name}`,
    kind: "stream",
    location: "local",
    current: false,
    commit: theirs,
  };

  const { conflicts } = await recordMerge(ctx, {
    ours,
    theirs,
    origin: "sidequest-finish",
    currentRef,
    otherRef,
    targetRef,
    label: "finish",
    force: false,
  });

  if (conflicts.length > 0) {
    // Leave the sidequest alive and mark it finishing: the user resolves in the
    // origin worktree, runs 'sd submit', then 'sd sidequest abandon <name>'.
    await mutateGlobalSidequests(undefined, (s) => {
      if (s.sidequests[entry.name]) {
        s.sidequests[entry.name].state = "finishing";
      }
    });
    // Nest the conflict list (OUTPUT.md s6) rather than emitting a
    // kind-discriminated flat stream of one summary record plus N path records.
    return structured("sidequest", [
      {
        status: "conflicted",
        name: entry.name,
        stream: entry.stream,
        conflicts: conflicts.map((c) => ({ path: c.path })),
      },
    ]);
  }

  // Clean merge: finalize the 2-parent commit now. The attached-branch guard in
  // finalizeMerge keeps HEAD attached when the target is the default branch.
  await finalizeMerge(ctx, { d: `Finish sidequest ${entry.name} into ${currentRef.name}` });
  const mergeCommit = revParse("HEAD", ctx.repoRoot);

  // Prune under a source lease: the stream-ref delete is a CAS to the tip we
  // merged, so a still-running agent's later commits are never destroyed.
  const pruned = await pruneSidequest(entry, { leaseTip: theirs, force: false });
  if (!pruned) {
    await mutateGlobalSidequests(undefined, (s) => {
      if (s.sidequests[entry.name]) {
        s.sidequests[entry.name].state = "finishing";
      }
    });
    return finishResult(entry.name, mergeCommit, [ours, theirs], false);
  }
  return finishResult(entry.name, mergeCommit, [ours, theirs], true);
}

async function abandonSidequest(name: string, force: boolean): Promise<ResultSet> {
  const entry = readGlobalSidequests().sidequests[name];
  if (!entry) {
    throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
  }
  if (!force) {
    assertSidequestClean(entry, "abandon");
  }
  await pruneSidequest(entry, { leaseTip: null, force });

  const rs = new ResultSet("sidequest");
  rs.addRecord([{ tag: "status", value: "abandoned" }, { tag: "name", value: name }], `Abandoned sidequest ${name}.`);
  return rs;
}

/** Whether the origin repo of an entry still exists on disk. */
function repoPresent(entry: SidequestEntry): boolean {
  return fs.existsSync(path.join(entry.repoRoot, ".git"));
}

/** Refuse if the sidequest worktree holds uncommitted or mid-merge state. */
function assertSidequestClean(entry: SidequestEntry, verb: string): void {
  // Nothing on disk to lose: a worktree that is already gone cannot strand work.
  if (!fs.existsSync(entry.path)) {
    return;
  }
  // Check the sidequest worktree's ACTUAL git state, not soda's pending.json:
  // auto-discovery only runs for the worktree a command runs in, so raw edits
  // made in the sidequest are invisible in pending.json until an sd command runs
  // there. `git status` is the source of truth and catches them.
  const status = git(["status", "--porcelain"], { cwd: entry.path });
  if (status.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: could not inspect sidequest ${entry.name} worktree at ${entry.path}: ${status.stderr.trim()}`,
    });
  }
  if (status.stdout.trim().length > 0) {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} has uncommitted changes.`,
      hint:
        verb === "abandon"
          ? `Finish it, or pass -f to discard the sidequest and its work.`
          : `Submit or revert them inside the sidequest first.`,
    });
  }
  if (!repoPresent(entry)) {
    return;
  }
  const workspaceDir = repoWorkspaceDir(entry.repoRoot);
  if (readConflicts(workspaceDir, entry.wtName).conflicts.length > 0) {
    throw new SodaError({ sdMessage: `soda: sidequest ${entry.name} has unresolved conflicts.` });
  }
  if (mergeTransactionExists(workspaceDir, entry.wtName)) {
    throw new SodaError({ sdMessage: `soda: sidequest ${entry.name} has a merge in progress.` });
  }
}

/**
 * Remove a sidequest: its git worktree, its stream ref, its soda state bucket,
 * and its registry/stream entries. When `leaseTip` is set (a finish prune), the
 * stream-ref delete is a CAS to that tip and is done FIRST: if the sidequest
 * advanced past it, the delete fails, nothing else is touched, and this returns
 * false so the caller reports "not pruned" instead of stranding live commits.
 *
 * Everything is resolved from the entry's `repoRoot` backlink, so prune works the
 * same whether invoked from inside the origin repo (finish) or from anywhere
 * (abandon). If the origin repo is gone, the worktree dir is best-effort removed
 * and the global registry entry dropped.
 */
async function pruneSidequest(
  entry: SidequestEntry,
  opts: { leaseTip: string | null; force: boolean },
): Promise<boolean> {
  if (!repoPresent(entry)) {
    if (fs.existsSync(entry.path)) {
      fs.rmSync(entry.path, { recursive: true, force: true });
    }
    await mutateGlobalSidequests(undefined, (s) => {
      delete s.sidequests[entry.name];
    });
    return true;
  }

  const repoRoot = entry.repoRoot;
  const workspaceDir = repoWorkspaceDir(repoRoot);

  // Capture the ref tip first so we can restore it if the worktree removal
  // below fails — otherwise a failed remove would leave a half-pruned sidequest
  // (ref gone, worktree + registry still present).
  const tipBefore = revParse(`refs/sd/streams/${entry.stream}`, repoRoot);

  if (opts.leaseTip) {
    const del = git(["update-ref", "-d", `refs/sd/streams/${entry.stream}`, opts.leaseTip], { cwd: repoRoot });
    if (del.status !== 0) {
      return false;
    }
  } else {
    git(["update-ref", "-d", `refs/sd/streams/${entry.stream}`], { cwd: repoRoot });
  }

  const removeArgs = opts.force
    ? ["worktree", "remove", "--force", entry.path]
    : ["worktree", "remove", entry.path];
  const rm = git(removeArgs, { cwd: repoRoot });
  if (rm.status !== 0) {
    // The dir may already be gone (manual cleanup); reconcile git's admin record.
    git(["worktree", "prune"], { cwd: repoRoot });
    if (fs.existsSync(entry.path)) {
      // Rollback the ref we just deleted so the sidequest stays fully intact and
      // the abandon/finish is cleanly retryable, rather than half-pruned.
      if (tipBefore) {
        git(["update-ref", `refs/sd/streams/${entry.stream}`, tipBefore], { cwd: repoRoot });
      }
      throw new SodaError({
        sdMessage: `soda: failed to remove sidequest worktree ${entry.path}: ${rm.stderr.trim()}`,
        hint: "Resolve it manually, then 'sd sidequest abandon' again (or pass -f).",
      });
    }
  }

  fs.rmSync(worktreeDir(workspaceDir, entry.wtName), { recursive: true, force: true });

  await mutateStreams(workspaceDir, (s) => {
    delete s.current[entry.wtName];
    delete s.streams[entry.stream];
  });
  await mutateGlobalSidequests(undefined, (s) => {
    delete s.sidequests[entry.name];
  });
  return true;
}

function finishResult(
  name: string,
  commit: string | null,
  parents: [string, string] | null,
  pruned: boolean,
): StructuredResult {
  // Single mutating result, List shape like submit/pack/undo. `parents` is an
  // explicit array (never a cardinality-varying scalar, OUTPUT.md s7); it is the
  // two merged tips, or empty when there was nothing to fold.
  return structured("sidequest", [
    {
      status: "finished",
      name,
      commit,
      parents: parents ?? [],
      pruned,
    },
  ]);
}
