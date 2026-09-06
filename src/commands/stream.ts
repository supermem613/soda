import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import { readPending, mutateState } from "../workspace/pending.js";
import { readHeadDirect } from "../git/head.js";
import { bootstrapConfigEntry } from "../git/configCache.js";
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
import { isObjectOrNull, isRuntimeString } from "../domain/runtime-type.js";

/**
 * sd stream — manage hidden, named lines of work.
 *
 * Bare `sd stream` lists streams. Explicit verbs:
 *   sd stream create <name>  — create and enter (fails if the stream exists)
 *   sd stream switch <name>  — enter an existing stream (fails if absent)
 *   sd stream delete <name>  — delete a named stream, returning to default when current
 *   sd stream bind <remote>/<branch> — persist the current stream remote bind
 *   sd stream unbind         — on default, restore and reattach the repository default branch
 *   sd stream compact [...]  — collapse unpushed history on the current stream
 *
 * Verb routing keeps literal stream names free (including create/switch/delete/compact).
 * A named stream lives as `refs/sd/streams/<name>` with detached HEAD. The `default`
 * stream re-attaches HEAD to the recorded base branch.
 */
export type StreamVerb = "list" | "create" | "switch" | "delete" | "bind" | "unbind" | "compact";

export function registerStream(globals: SdGlobalOpts) {
  return async (
    verbOrName: string | undefined,
    nameOrOpts?: string | {
      noHooks?: boolean;
      n?: boolean;
      reason?: string;
      base?: string;
      threshold?: string;
    },
    maybeOpts?: {
      noHooks?: boolean;
      n?: boolean;
      reason?: string;
      base?: string;
      threshold?: string;
    },
  ) => {
    // Route shapes:
    //   list:    registerStream()()  or registerStream()(undefined, opts)
    //   verb:    registerStream()(verb, name?, opts)
    // Legacy positional name is rejected at the CLI layer; keep handler strict.
    let verb: StreamVerb = "list";
    let name: string | undefined;
    type CmdOptsValueContract = {
      noHooks?: boolean;
      n?: boolean;
      reason?: string;
      base?: string;
      threshold?: string;
    };
let cmdOpts: CmdOptsValueContract = {};

    if (verbOrName === undefined) {
      cmdOpts = /* SAFETY: asserted as typeof cmdOpts. */ (isObjectOrNull(nameOrOpts) && nameOrOpts !== null ? nameOrOpts : {}) as typeof cmdOpts;
    } else if (
      verbOrName === "list"
      || verbOrName === "create"
      || verbOrName === "switch"
      || verbOrName === "delete"
      || verbOrName === "bind"
      || verbOrName === "unbind"
      || verbOrName === "compact"
    ) {
      verb = verbOrName;
      if (isRuntimeString(nameOrOpts)) {
        name = nameOrOpts;
        cmdOpts = maybeOpts ?? {};
      } else {
        cmdOpts = nameOrOpts ?? {};
      }
    } else {
      throw new SodaError({
        sdMessage: `soda: unknown 'sd stream' subcommand '${verbOrName}'.`,
        hint: "Use: sd stream | sd stream create <name> | sd stream switch <name> | sd stream delete <name> | sd stream bind <remote>/<branch> | sd stream unbind | sd stream compact.",
      });
    }

    if (verb === "compact") {
      if (name !== undefined) {
        throw new SodaError({
          sdMessage: "soda: stream compact does not take a stream name.",
          hint: "Compact acts on the current stream. Switch first with 'sd stream switch <name>', then run 'sd stream compact'.",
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
          throw new SodaError({ sdMessage: "soda: -t must be a positive byte count." });
        }
        compactOpts.threshold = parsed;
      }
      return registerStreamCompact(globals)(compactOpts);
    }

    if (verb === "bind") {
      if (!name) {
        throw new SodaError({
          sdMessage: "Usage: stream bind <remote>/<branch>",
          hint: "Example: sd stream bind origin/main",
        });
      }
      return runCommand("stream", globals, async (ctx) => bindCurrentStream(ctx, name));
    }

    if (verb === "unbind") {
      if (name !== undefined) {
        throw new SodaError({
          sdMessage: "soda: stream unbind does not take a target.",
          hint: "Run 'sd stream unbind' on the current stream.",
        });
      }
      return runStreamUnbind(globals, !!cmdOpts.noHooks);
    }

    if (verb === "create" || verb === "switch") {
      if (!name) {
        throw new SodaError({ sdMessage: `Usage: stream ${verb} <name>` });
      }
      return runStreamSwitch(globals, name, !!cmdOpts.noHooks, verb);
    }

    if (verb === "delete") {
      if (!name) {
        throw new SodaError({ sdMessage: "Usage: stream delete <name>" });
      }
      if (!isValidPendingClName(name)) {
        throw invalidPendingClName(name);
      }
      return runStreamDelete(globals, name, !!cmdOpts.noHooks);
    }

    return runCommand("stream", globals, async (ctx) => {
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

interface RemoteBindTarget {
  remote: string;
  remoteBranch: string;
}

function parseRemoteBindTarget(target: string): RemoteBindTarget {
  const slash = target.indexOf("/");
  if (slash <= 0 || slash === target.length - 1) {
    throw new SodaError({
      sdMessage: "soda: bind target must be <remote>/<branch>.",
      hint: "Example: sd stream bind origin/main",
    });
  }
  return { remote: target.slice(0, slash), remoteBranch: target.slice(slash + 1) };
}

function configuredGitInitDefaultBranch(repoRoot: string): string | undefined {
  const entry = bootstrapConfigEntry(repoRoot, "init.defaultBranch");
  const value = entry?.value.trim() ?? "";
  return value.length > 0 ? value : undefined;
}

function gitInitDefaultBranch(repoRoot: string): string {
  const value = configuredGitInitDefaultBranch(repoRoot);
  if (!value) {
    throw new SodaError({
      sdMessage: "soda: stream unbind on the default stream requires git config init.defaultBranch.",
      hint: "Set init.defaultBranch, or bind explicitly: sd stream bind origin/<branch>.",
    });
  }
  return value;
}

async function ensureCurrentStreamName(
  ctx: { workspaceDir: string; wtName: string },
): Promise<string> {
  let state = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (state.current[ctx.wtName] === undefined) {
    state = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === undefined) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  return currentStream(state, ctx.wtName);
}

async function bindCurrentStream(
  ctx: { repoRoot: string; workspaceDir: string; wtName: string },
  target: string,
): Promise<ResultSet> {
  const { remote, remoteBranch } = parseRemoteBindTarget(target);
  const streamName = await ensureCurrentStreamName(ctx);
  await mutateStreams(ctx.workspaceDir, (s) => {
    const existing = s.streams[streamName];
    s.streams[streamName] = {
      ...(existing ?? { name: streamName, createdAt: new Date().toISOString() }),
      remote,
      remoteBranch,
    };
  });

  const rs = new ResultSet("stream");
  rs.addRecord(
    [
      { tag: "name", value: streamName },
      { tag: "action", value: "bound" },
      { tag: "remote", value: remote },
      { tag: "remoteBranch", value: remoteBranch },
    ],
    `Bound stream ${streamName} to ${remote}/${remoteBranch}.`,
  );
  return rs;
}

async function unbindCurrentStream(
  ctx: { repoRoot: string; workspaceDir: string; wtName: string; homeDir: string },
  hookEntries: LifecycleHookEntry[],
  noHooks: boolean,
): Promise<ResultSet> {
  const streamName = await ensureCurrentStreamName(ctx);
  const state = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  const restoredBranch =
    streamName === DEFAULT_STREAM
      ? state.defaultBranch ?? gitInitDefaultBranch(ctx.repoRoot)
      : undefined;
  if (streamName === DEFAULT_STREAM) {
    await switchStream(ctx, DEFAULT_STREAM, {
      noHooks,
      hookEntries,
      mode: "switch",
    });
  }
  let remote = "origin";
  await mutateStreams(ctx.workspaceDir, (s) => {
    const existing = s.streams[streamName] ?? { name: streamName, createdAt: new Date().toISOString() };
    remote = existing.remote ?? "origin";
    existing.remoteBranch = restoredBranch;
    s.streams[streamName] = existing;
  });

  const rs = new ResultSet("stream");
  rs.addRecord(
    [
      { tag: "name", value: streamName },
      { tag: "action", value: "unbound" },
      { tag: "remote", value: remote },
      ...(restoredBranch ? [{ tag: "remoteBranch", value: restoredBranch }] : []),
    ],
    streamName === DEFAULT_STREAM
      ? `Restored default stream bind to ${remote}/${restoredBranch}.`
      : `Cleared named stream ${streamName} remote bind.`,
  );
  return rs;
}

async function runStreamUnbind(globals: SdGlobalOpts, noHooks: boolean): Promise<void> {
  const hookEntries: LifecycleHookEntry[] = [];
  globals.lifecycleHooks = hookEntries;
  const previousHost = globals.host;
  const capture = createCapturingHost(previousHost ?? productionHost);
  globals.host = capture.host;
  try {
    await runCommand("stream", globals, async (ctx) =>
      guardedMutation(ctx.workspaceDir, ctx.wtName, "unbinding stream", () =>
        unbindCurrentStream(ctx, hookEntries, noHooks),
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

async function deleteStream(
  ctx: { repoRoot: string; workspaceDir: string; wtName: string; homeDir: string },
  name: string,
  hookEntries: LifecycleHookEntry[],
  noHooks: boolean,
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
  if (!state.streams[name]) {
    throw new SodaError({ sdMessage: `soda: no such stream ${name}.` });
  }
  if (name === currentStream(state, ctx.wtName)) {
    await switchStream(ctx, DEFAULT_STREAM, { noHooks, hookEntries, mode: "switch" });
    const defaultState = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
    if (!defaultState.streams[DEFAULT_STREAM]?.remoteBranch && configuredGitInitDefaultBranch(ctx.repoRoot)) {
      await unbindCurrentStream(ctx, hookEntries, noHooks);
    }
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

async function runStreamDelete(globals: SdGlobalOpts, name: string, noHooks: boolean): Promise<void> {
  const hookEntries: LifecycleHookEntry[] = [];
  globals.lifecycleHooks = hookEntries;
  const previousHost = globals.host;
  const capture = createCapturingHost(previousHost ?? productionHost);
  globals.host = capture.host;
  try {
    await runCommand("stream", globals, async (ctx) =>
      guardedMutation(ctx.workspaceDir, ctx.wtName, "deleting stream", () =>
        deleteStream(ctx, name, hookEntries, noHooks),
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

/**
 * A stream switch buffers its own envelope so the repo's post-checkout hook,
 * which can only run after HEAD has moved, can still be reported inside the
 * single JSON envelope this command is allowed to print.
 */
async function runStreamSwitch(
  globals: SdGlobalOpts,
  name: string,
  noHooks: boolean,
  mode: "create" | "switch",
): Promise<void> {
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
        switchStream(ctx, name, { noHooks, hookEntries, mode }),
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
  opts: { noHooks?: boolean; hookEntries?: LifecycleHookEntry[]; mode: "create" | "switch" },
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
      hint: "Resolve each file ('sd resolve <file> -a <ref>'), then 'sd submit'. 'sd conflicts' lists what remains.",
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

  const exists = name === DEFAULT_STREAM || Boolean(state.streams[name]);
  if (opts.mode === "create") {
    if (exists) {
      throw new SodaError({
        sdMessage: `soda: stream ${name} already exists.`,
        hint: `Switch with 'sd stream switch ${name}'.`,
      });
    }
  } else if (!exists) {
    throw new SodaError({
      sdMessage: `soda: no such stream ${name}.`,
      hint: `Create it with 'sd stream create ${name}'.`,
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
  const action = opts.mode === "create" ? "created" : "switched";
  rs.addRecord(
    [
      { tag: "name", value: name },
      { tag: "current", value: true },
      { tag: "action", value: action },
    ],
    opts.mode === "create" ? `Created and entered stream ${name}.` : `Now on stream ${name}.`,
  );
  return rs;
}
