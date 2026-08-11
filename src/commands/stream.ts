import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import { readPending, mutateState } from "../workspace/pending.js";
import { readHeadDirect } from "../git/head.js";
import { pal } from "../git/pal.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { DEFAULT_STREAM, isValidPendingClName } from "../domain/types.js";
import { guardedMutation } from "../workspace/carryJournal.js";
import { mergeTransactionExists } from "../workspace/mergeTransaction.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { activeSidequestFor } from "../sidequest/active.js";
import { runLifecycleHook, lifecycleHooksEnabled, type LifecycleHookEntry } from "../git/lifecycleHooks.js";
import { buildLifecycleEnvelopeFromBase } from "./reconcileShared.js";
import { createCapturingHost, productionHost, ExitSignal } from "../platform/host.js";
import { registerStreamCompact, type StreamCompactOpts } from "./streamCompact.js";

/**
 * sd stream [<name>] — manage hidden, named lines of work.
 *
 * Bare `sd stream` lists the repo's streams, marking the one this worktree is
 * on. `sd stream <name>` switches this worktree onto a stream (creating it if
 * needed). `sd stream -c` / `--compact` collapses unpushed commits onto a
 * verified base while keeping the tip tree. Compact is flag-only so the name
 * slot stays free for real stream names (including "compact"). A named stream
 * lives as `refs/sd/streams/<name>` and is checked out with a detached HEAD, so
 * it never appears as a git branch. The `default` stream is the repo's base
 * stream; switching to it re-attaches HEAD to the recorded base branch.
 */
export function registerStream(globals: SdGlobalOpts) {
  return async (
    name: string | undefined,
    cmdOpts: {
      d?: boolean;
      c?: boolean;
      compact?: boolean;
      noHooks?: boolean;
      n?: boolean;
      reason?: string;
      base?: string;
      threshold?: string;
    },
  ) => {
    const compact = !!(cmdOpts.c || cmdOpts.compact);
    if (compact) {
      if (cmdOpts.d) {
        throw new SodaError({
          sdMessage: "soda: stream -c does not take -d.",
          hint: "Run 'sd stream -c -n' to preview, or 'sd stream -c --reason \"…\"' to apply.",
        });
      }
      if (name !== undefined) {
        throw new SodaError({
          sdMessage: "soda: stream -c does not take a stream name.",
          hint: "Compact acts on the current stream. Switch first with 'sd stream <name>', then run 'sd stream -c'.",
        });
      }
      const compactOpts: StreamCompactOpts = {
        n: !!cmdOpts.n,
        reason: cmdOpts.reason,
        base: cmdOpts.base,
      };
      if (cmdOpts.threshold !== undefined) {
        const parsed = Number.parseInt(cmdOpts.threshold, 10);
        if (!Number.isFinite(parsed) || parsed <= 0) {
          throw new SodaError({ sdMessage: "soda: --threshold must be a positive byte count." });
        }
        compactOpts.threshold = parsed;
      }
      return registerStreamCompact(globals)(compactOpts);
    }
    if (!cmdOpts.d && name !== undefined) {
      return runStreamSwitch(globals, name, !!cmdOpts.noHooks);
    }
    return runCommand("stream", globals, async (ctx) => {
      if (cmdOpts.d) {
        if (!name) {
          throw new SodaError({ sdMessage: "Usage: stream -d <name>" });
        }
        if (!isValidPendingClName(name)) {
          throw invalidPendingClName(name);
        }
        return deleteStream(ctx, name);
      }
      let state = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
      if (state.current[ctx.wtName] === undefined) {
        state = await mutateStreams(ctx.workspaceDir, (s) => {
          if (s.current[ctx.wtName] === undefined) {
            s.current[ctx.wtName] = DEFAULT_STREAM;
          }
        });
      }
      const current = currentStream(state, ctx.wtName);
      const rs = new ResultSet("stream");
      const names = Object.keys(state.streams).sort((a, b) =>
        a === current ? -1 : b === current ? 1 : a < b ? -1 : a > b ? 1 : 0,
      );
      for (const streamName of names) {
        const isCurrent = streamName === current;
        const binding = state.streams[streamName];
        const tags = [
          { tag: "name", value: streamName },
          { tag: "current", value: isCurrent },
        ];
        if (binding?.remoteBranch) {
          tags.push({ tag: "remote", value: binding.remote ?? "origin" });
          tags.push({ tag: "remoteBranch", value: binding.remoteBranch });
          if (binding.pr?.sourceRef) {
            tags.push({ tag: "prSourceRef", value: binding.pr.sourceRef });
          }
          if (binding.pr?.targetRef) {
            tags.push({ tag: "prTargetRef", value: binding.pr.targetRef });
          }
          if (binding.pr?.targetSource) {
            tags.push({ tag: "prTargetSource", value: binding.pr.targetSource });
          }
          if (binding.pr?.lastSeenRemoteTip) {
            tags.push({ tag: "prLastSeenRemoteTip", value: binding.pr.lastSeenRemoteTip });
          }
        }
        const bound = binding?.remoteBranch ? ` -> ${binding.remote ?? "origin"}/${binding.remoteBranch}` : "";
        rs.addRecord(tags, `${isCurrent ? "* " : "  "}${streamName}${bound}`);
      }
      return rs;
    });
  };
}

async function deleteStream(
  ctx: { repoRoot: string; workspaceDir: string; wtName: string },
  name: string,
): Promise<ResultSet> {
  if (name === DEFAULT_STREAM) {
    throw new SodaError({ sdMessage: "soda: the default stream cannot be deleted." });
  }
  let state = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (state.current[ctx.wtName] === undefined) {
    state = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === undefined) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  if (name === currentStream(state, ctx.wtName)) {
    throw new SodaError({
      sdMessage: `soda: cannot delete the current stream ${name}.`,
      hint: "Switch away first: sd stream default.",
    });
  }
  if (!state.streams[name]) {
    throw new SodaError({ sdMessage: `soda: no such stream ${name}.` });
  }

  // Remove the anchoring ref (best-effort: a missing ref is fine).
  pal.refs.deleteRef(`refs/sd/streams/${name}`, ctx.repoRoot);

  await mutateStreams(ctx.workspaceDir, (s) => {
    delete s.streams[name];
  });

  const rs = new ResultSet("stream");
  rs.addRecord(
    [
      { tag: "name", value: name },
      { tag: "action", value: "deleted" },
    ],
    `Deleted stream ${name}.`,
  );
  return rs;
}

/**
 * A stream switch buffers its own envelope so the repo's post-checkout hook,
 * which can only run after HEAD has moved, can still be reported inside the
 * single JSON envelope this command is allowed to print.
 */
async function runStreamSwitch(globals: SdGlobalOpts, name: string, noHooks: boolean): Promise<void> {
  if (!isValidPendingClName(name)) {
    throw invalidPendingClName(name);
  }
  const hookEntries: LifecycleHookEntry[] = [];
  // The runtime writes the journal end record from inside runCommand, so hand it
  // the same array the boundary populates rather than parsing it back out of stdout.
  globals.lifecycleHooks = hookEntries;
  const previousHost = globals.host;
  const capture = createCapturingHost(previousHost ?? productionHost);
  globals.host = capture.host;
  try {
    await runCommand("stream", globals, async (ctx) =>
      // Hold the carry guard across the whole stream switch: an interrupted
      // pull's journal would otherwise be stranded once HEAD moves. The guard
      // is the outermost lock, so the inner mutateStreams (WORKSPACE) is safe.
      guardedMutation(ctx.workspaceDir, ctx.wtName, "switching streams", () =>
        switchStream(ctx, name, { noHooks, hookEntries }),
      ),
    );
  } catch (err) {
    if (!(err instanceof ExitSignal)) {
      throw err;
    }
  } finally {
    globals.host = previousHost;
  }

  (previousHost ?? productionHost).out(
    buildLifecycleEnvelopeFromBase("stream", capture.output(), hookEntries, globals.workingDir, "post-checkout"),
  );
}

async function switchStream(
  ctx: { repoRoot: string; workspaceDir: string; wtName: string; homeDir: string },
  name: string,
  opts: { noHooks?: boolean; hookEntries?: LifecycleHookEntry[] } = {},
): Promise<ResultSet> {
  const sidequest = activeSidequestFor(ctx.repoRoot, ctx.wtName, ctx.homeDir);
  if (sidequest && name !== sidequest.stream) {
    throw new SodaError({
      sdMessage: `soda: sidequest ${sidequest.name} is bound to stream ${sidequest.stream}; switching away would leave it behind.`,
      hint: `Finish or abandon sidequest ${sidequest.name}, or start a nested sidequest.`,
    });
  }

  // A pending merge is anchored to the stream it targets; switching away (or
  // starting a new stream) would let a later submit finalize it from the wrong
  // context. Refuse until the merge is finalized.
  if (mergeTransactionExists(ctx.workspaceDir, ctx.wtName)) {
    throw new SodaError({
      sdMessage: "soda: a stream merge is in progress; finalize it before switching streams.",
      hint: "Resolve each file ('sd resolve <file> --accept <ref>'), then 'sd submit'. 'sd conflicts' lists what remains.",
    });
  }

  const head = readHeadDirect(ctx.repoRoot);
  let state = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (state.current[ctx.wtName] === undefined) {
    state = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === undefined) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  // Capture the real branch the default stream re-attaches to, the first time
  // this worktree leaves it while still attached.
  const baseBranch = state.defaultBranch ?? (head.ref ? head.ref.replace(/^refs\/heads\//, "") : undefined);

  // The commit the worktree would move to. A new named stream forks at the
  // current commit, so it never moves the tree.
  const targetCommit =
    name === DEFAULT_STREAM
      ? (baseBranch ? pal.history.revParse(`refs/heads/${baseBranch}`, ctx.repoRoot) : null)
      : (state.streams[name]?.tip ?? head.sha);

  // Guard: a worktree-moving switch with opened files would strand pending
  // work and desync the workspace's have-revisions. Refuse loudly. Starting a
  // new stream (targetCommit === head.sha) is always allowed.
  if (targetCommit && head.sha && targetCommit !== head.sha) {
    const pending = readPending(ctx.workspaceDir, ctx.wtName);
    const openedTotal = Object.values(pending.changelists).reduce((n, ch) => n + ch.files.length, 0);
    if (openedTotal > 0) {
      throw new SodaError({
        sdMessage: `soda: ${openedTotal} opened file(s) would be left behind switching to ${name}.`,
        hint: "Submit or revert your opened files first.",
      });
    }
  }

  if (name === DEFAULT_STREAM) {
    if (!baseBranch) {
      throw new SodaError({ sdMessage: "soda: no base branch recorded to return to." });
    }
    const co = pal.worktree.checkout(baseBranch, ctx.repoRoot);
    if (co.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to switch to ${baseBranch}: ${co.stderr.trim()}` });
    }
  } else {
    let tip = state.streams[name]?.tip;
    if (!tip) {
      if (!head.sha) {
        throw new SodaError({ sdMessage: "soda: cannot start a stream on an unborn HEAD." });
      }
      tip = head.sha;
      const mk = pal.refs.updateRef(`refs/sd/streams/${name}`, tip, ctx.repoRoot);
      if (mk.status !== 0) {
        throw new SodaError({ sdMessage: `soda: failed to create stream ref: ${mk.stderr.trim()}` });
      }
    }
    const co = pal.worktree.checkoutDetach(tip, ctx.repoRoot);
    if (co.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to check out stream ${name}: ${co.stderr.trim()}` });
    }
  }

  await mutateStreams(ctx.workspaceDir, (s) => {
    if (baseBranch && !s.defaultBranch) {
      s.defaultBranch = baseBranch;
    }
    if (name !== DEFAULT_STREAM && !s.streams[name]) {
      s.streams[name] = { name, createdAt: new Date().toISOString(), tip: head.sha ?? undefined };
    }
    s.current[ctx.wtName] = name;
  });
  // The switch intentionally moved HEAD; record it so the next command's D8
  // drift check does not flag this as an external rewrite. Prefer the fs HEAD
  // reader over rev-parse: checkout already updated refs, so a spawn here is
  // pure tax on every moving switch.
  const movedTo = readHeadDirect(ctx.repoRoot).sha;
  await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
    s.lastKnownHEAD = movedTo;
    s.lastReconcileAt = new Date().toISOString();
  });

  // The repo's own post-checkout hook belongs at this verb boundary, and only
  // here: soda's internal git calls route through an empty core.hooksPath, so
  // git never fires it for them. Gate on HEAD actually moving, because starting
  // a new stream forks at the current commit and leaves the worktree alone.
  // Pass git's own argument contract, since a hook that inspects $3 to tell a
  // branch checkout from a file checkout misbehaves without it.
  if (opts.hookEntries && head.sha && movedTo && head.sha !== movedTo) {
    opts.hookEntries.push(
      runLifecycleHook(ctx.repoRoot, "post-checkout", [head.sha, movedTo, "1"], {
        noHooks: opts.noHooks,
        configEnabled: lifecycleHooksEnabled({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir }),
      }),
    );
  }

  const rs = new ResultSet("stream");
  rs.addRecord(
    [
      { tag: "name", value: name },
      { tag: "current", value: true },
      { tag: "action", value: "switched" },
    ],
    `Now on stream ${name}.`,
  );
  return rs;
}
