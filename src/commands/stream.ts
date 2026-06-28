import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import { readPending, mutateState } from "../workspace/pending.js";
import { readHeadDirect, mainGitDir } from "../git/head.js";
import { git, revParse } from "../git/plumbing.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { DEFAULT_STREAM, isValidPendingClName } from "../domain/types.js";
import { guardedMutation } from "../workspace/carryJournal.js";
import { mergeTransactionExists } from "../workspace/mergeTransaction.js";
import { readGlobalSidequests } from "../workspace/globalSidequests.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd stream [<name>] — manage hidden, named lines of work (Phase A).
 *
 * Bare `sd stream` lists the repo's streams, marking the one this worktree is
 * on. `sd stream <name>` switches this worktree onto a stream (creating it if
 * needed). A named stream lives as `refs/sd/streams/<name>` and is checked out
 * with a detached HEAD, so it never appears as a git branch. The `default`
 * stream is the repo's real git branch; switching to it re-attaches HEAD.
 */
export function registerStream(globals: SdGlobalOpts) {
  return async (name: string | undefined, cmdOpts: { d?: boolean }) => {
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
      if (name !== undefined) {
        if (!isValidPendingClName(name)) {
          throw invalidPendingClName(name);
        }
        // Hold the carry guard across the whole stream switch: an interrupted
        // pull's journal would otherwise be stranded once HEAD moves. The guard
        // is the outermost lock, so the inner mutateStreams (WORKSPACE) is safe.
        return guardedMutation(ctx.workspaceDir, ctx.wtName, "switching streams", () =>
          switchStream(ctx, name),
        );
      }

      const state = readStreams(ctx.workspaceDir);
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
  const state = readStreams(ctx.workspaceDir);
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
  git(["update-ref", "-d", `refs/sd/streams/${name}`], { cwd: ctx.repoRoot });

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

function mainRepoRootOf(repoRoot: string): string {
  return path.dirname(mainGitDir(repoRoot));
}

async function switchStream(
  ctx: { repoRoot: string; workspaceDir: string; wtName: string },
  name: string,
): Promise<ResultSet> {
  const mainRepoRoot = mainRepoRootOf(ctx.repoRoot);
  const registry = readGlobalSidequests();
  const sidequest = Object.values(registry.sidequests).find(
    (entry) => entry.wtName === ctx.wtName && entry.repoRoot === mainRepoRoot && entry.state === "active",
  );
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
  const state = readStreams(ctx.workspaceDir);
  // Capture the real branch the default stream maps to, the first time this
  // worktree leaves it while still attached.
  const baseBranch = state.defaultBranch ?? (head.ref ? head.ref.replace(/^refs\/heads\//, "") : undefined);

  // The commit the worktree would move to. A new named stream forks at the
  // current commit, so it never moves the tree.
  const targetCommit =
    name === DEFAULT_STREAM
      ? (baseBranch ? revParse(`refs/heads/${baseBranch}`, ctx.repoRoot) : null)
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
    const co = git(["checkout", baseBranch], { cwd: ctx.repoRoot });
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
      const mk = git(["update-ref", `refs/sd/streams/${name}`, tip], { cwd: ctx.repoRoot });
      if (mk.status !== 0) {
        throw new SodaError({ sdMessage: `soda: failed to create stream ref: ${mk.stderr.trim()}` });
      }
    }
    const co = git(["checkout", "--detach", tip], { cwd: ctx.repoRoot });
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
  // drift check does not flag this as an external rewrite.
  const movedTo = revParse("HEAD", ctx.repoRoot);
  await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
    s.lastKnownHEAD = movedTo;
    s.lastReconcileAt = new Date().toISOString();
  });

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
