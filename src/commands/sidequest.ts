import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { StructuredResult, structured } from "../domain/StructuredResult.js";
import { runCommand } from "../runtime.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { git, revParse, isAncestor, revListCount } from "../git/plumbing.js";
import { readHeadDirect, worktreeName } from "../git/head.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import { readSidequests, mutateSidequests } from "../workspace/sidequests.js";
import { readConflicts } from "../workspace/conflicts.js";
import { mergeTransactionExists } from "../workspace/mergeTransaction.js";
import { worktreeDir } from "../workspace/paths.js";
import { resolveSidequestRoot, tryRemoveWorktreeDir, sweepOrphanedSidequests } from "../workspace/sidequestReclaim.js";
import { recordMerge } from "./reconcileShared.js";
import { finalizeMerge } from "./submit.js";
import { DEFAULT_STREAM, isValidPendingClName } from "../domain/types.js";
import type { SdGlobalOpts, SideRef, SidequestEntry } from "../domain/types.js";
import type { SdContext } from "../context.js";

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
 * The op dispatch mirrors `sd config [op]`: one flat command so the JSON error
 * envelope and route leanness behave exactly like every other command.
 */
export function registerSidequest(globals: SdGlobalOpts) {
  return async (op: string | undefined, name: string | undefined, cmdOpts: { root?: string; f?: boolean }) => {
    return runCommand("sidequest", globals, async (ctx) => {
      const verb = op ?? "list";
      switch (verb) {
        case "list":
          return listSidequests(ctx);
        case "start":
          requireName(verb, name);
          return startSidequest(ctx, name!, cmdOpts.root);
        case "finish":
          return finishSidequest(ctx, name);
        case "abandon":
          requireName(verb, name);
          return abandonSidequest(ctx, name!, Boolean(cmdOpts.f));
        case "path":
          requireName(verb, name);
          return pathSidequest(ctx, name!);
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

async function startSidequest(ctx: SdContext, name: string, rootOpt: string | undefined): Promise<ResultSet> {
  // Reclaim any orphaned husk this workspace left behind before minting new work.
  // Best-effort and registry-scoped: a still-pinned husk must never fail start.
  await sweepOrphanedSidequests(ctx.repoRoot, ctx.workspaceDir);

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
  if (readSidequests(ctx.workspaceDir).sidequests[name]) {
    throw new SodaError({ sdMessage: `soda: a sidequest named ${name} already exists.` });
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

  const root = resolveSidequestRoot(ctx.repoRoot, ctx.workspaceDir, rootOpt);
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
    stream: name,
    originStream,
    originRef,
    baseSha,
    state: "active",
    createdAt,
  };
  await mutateSidequests(ctx.workspaceDir, (s) => {
    s.sidequests[name] = entry;
  });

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
function originAhead(ctx: SdContext, entry: SidequestEntry): number {
  const originTip = revParse(entry.originRef, ctx.repoRoot);
  if (!originTip) {
    return 0;
  }
  return revListCount(entry.baseSha, originTip, ctx.repoRoot);
}

function listSidequests(ctx: SdContext): ResultSet {
  const registry = readSidequests(ctx.workspaceDir);
  const rs = new ResultSet("sidequest");
  for (const name of Object.keys(registry.sidequests).sort()) {
    const e = registry.sidequests[name];
    const tip = revParse(`refs/sd/streams/${e.stream}`, ctx.repoRoot);
    rs.addRecord(
      [
        { tag: "name", value: e.name },
        { tag: "path", value: e.path },
        { tag: "stream", value: e.stream },
        { tag: "originStream", value: e.originStream },
        { tag: "state", value: e.state },
        { tag: "mergedCommit", value: e.mergedCommit ?? null },
        { tag: "tip", value: tip },
        { tag: "originAhead", value: originAhead(ctx, e) },
      ],
      `${e.name} -> ${e.path}`,
    );
  }
  return rs;
}

function pathSidequest(ctx: SdContext, name: string): ResultSet {
  const entry = readSidequests(ctx.workspaceDir).sidequests[name];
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
  const registry = readSidequests(ctx.workspaceDir);
  if (name) {
    const entry = registry.sidequests[name];
    if (!entry) {
      throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
    }
    return entry;
  }
  const mine = Object.values(registry.sidequests).filter((e) => e.originWtName === ctx.wtName);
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

  // An orphaned sidequest is terminal: its work was already folded (or
  // discarded) and only the directory husk remains, awaiting reclaim. Re-running
  // finish here must never re-merge; refuse with a clear pointer to reclaim.
  if (entry.state === "orphaned") {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} is orphaned; its work was already finished${entry.mergedCommit ? ` as ${entry.mergedCommit}` : ""}.`,
      hint: "Its directory could not be removed earlier. Run 'sd doctor --fix', or start a new sidequest to reclaim it.",
    });
  }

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
  assertSidequestClean(ctx, entry, "finish");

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
    const outcome = await pruneSidequest(ctx, entry, { leaseTip: theirs, mergedCommit: ours });
    if (outcome === "leaseFailed") {
      await markFinishing(ctx, entry.name);
      return finishResult(entry.name, ours, null, false);
    }
    return finishResult(entry.name, ours, null, outcome === "removed");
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
    await markFinishing(ctx, entry.name);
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
  // merged, so a still-running agent's later commits are never destroyed. A
  // lease failure means the sidequest advanced; keep it finishing for retry. A
  // dir that cannot be removed leaves the entry orphaned (set inside prune), with
  // the merge already committed and folded.
  const outcome = await pruneSidequest(ctx, entry, { leaseTip: theirs, mergedCommit: mergeCommit });
  if (outcome === "leaseFailed") {
    await markFinishing(ctx, entry.name);
    return finishResult(entry.name, mergeCommit, [ours, theirs], false);
  }
  return finishResult(entry.name, mergeCommit, [ours, theirs], outcome === "removed");
}

/** Mark a sidequest `finishing`: a conflicted or lease-failed finish awaiting resolve + submit. */
async function markFinishing(ctx: SdContext, name: string): Promise<void> {
  await mutateSidequests(ctx.workspaceDir, (s) => {
    if (s.sidequests[name]) {
      s.sidequests[name].state = "finishing";
    }
  });
}

async function abandonSidequest(ctx: SdContext, name: string, force: boolean): Promise<ResultSet> {
  const entry = readSidequests(ctx.workspaceDir).sidequests[name];
  if (!entry) {
    throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
  }
  if (!force) {
    assertSidequestClean(ctx, entry, "abandon");
  }
  const outcome = await pruneSidequest(ctx, entry, { leaseTip: null, mergedCommit: null });

  const rs = new ResultSet("sidequest");
  if (outcome === "orphaned") {
    rs.addRecord(
      [{ tag: "status", value: "orphaned" }, { tag: "name", value: name }],
      `Abandoned sidequest ${name}; its directory could not be removed and will be reclaimed later.`,
    );
  } else {
    rs.addRecord([{ tag: "status", value: "abandoned" }, { tag: "name", value: name }], `Abandoned sidequest ${name}.`);
  }
  return rs;
}

/** Refuse if the sidequest worktree holds uncommitted or mid-merge state. */
function assertSidequestClean(ctx: SdContext, entry: SidequestEntry, verb: string): void {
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
  if (readConflicts(ctx.workspaceDir, entry.wtName).conflicts.length > 0) {
    throw new SodaError({ sdMessage: `soda: sidequest ${entry.name} has unresolved conflicts.` });
  }
  if (mergeTransactionExists(ctx.workspaceDir, entry.wtName)) {
    throw new SodaError({ sdMessage: `soda: sidequest ${entry.name} has a merge in progress.` });
  }
}

/** Outcome of a prune: the husk was removed, left orphaned, or the lease failed. */
type PruneOutcome = "removed" | "orphaned" | "leaseFailed";

/**
 * Retire a sidequest: delete its stream ref, tear down its soda bookkeeping, and
 * BEST-EFFORT remove its worktree directory. When `leaseTip` is set (a finish
 * prune), the stream-ref delete is a CAS to that tip and is done FIRST: if the
 * sidequest advanced past it the delete fails, nothing else is touched, and this
 * returns `leaseFailed` instead of stranding live commits.
 *
 * Once the ref is deleted the fold is irreversible, so this never rolls back and
 * never throws on a removal failure. A directory that cannot be removed (e.g. a
 * process cwd pins it) leaves the entry `orphaned` with `mergedCommit` recorded;
 * it is reclaimed later by `sidequest start` or `sd doctor --fix`. A clean
 * removal drops the registry entry entirely and returns `removed`.
 */
async function pruneSidequest(
  ctx: SdContext,
  entry: SidequestEntry,
  opts: { leaseTip: string | null; mergedCommit: string | null },
): Promise<PruneOutcome> {
  if (opts.leaseTip) {
    const del = git(["update-ref", "-d", `refs/sd/streams/${entry.stream}`, opts.leaseTip], { cwd: ctx.repoRoot });
    if (del.status !== 0) {
      return "leaseFailed";
    }
  } else {
    git(["update-ref", "-d", `refs/sd/streams/${entry.stream}`], { cwd: ctx.repoRoot });
  }

  // The stream is logically dead now. Tear down soda bookkeeping under <repo>/.sd
  // (always removable) before the physical reclaim attempt.
  fs.rmSync(worktreeDir(ctx.workspaceDir, entry.wtName), { recursive: true, force: true });
  await mutateStreams(ctx.workspaceDir, (s) => {
    delete s.current[entry.wtName];
    delete s.streams[entry.stream];
  });

  if (tryRemoveWorktreeDir(ctx.repoRoot, entry.path)) {
    await mutateSidequests(ctx.workspaceDir, (s) => {
      delete s.sidequests[entry.name];
    });
    return "removed";
  }

  // The directory is pinned. Keep the entry as a terminal orphan to reclaim later;
  // do NOT roll back or throw — the merge already happened.
  await mutateSidequests(ctx.workspaceDir, (s) => {
    const e = s.sidequests[entry.name];
    if (e) {
      e.state = "orphaned";
      if (opts.mergedCommit) {
        e.mergedCommit = opts.mergedCommit;
      }
    }
  });
  return "orphaned";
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
