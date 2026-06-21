import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { readStreams, currentStream, mutateStreams } from "../sidecar/streams.js";
import { readHeadDirect } from "../git/head.js";
import { git } from "../git/plumbing.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { DEFAULT_STREAM, isValidPendingClName } from "../domain/types.js";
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
  return async (name: string | undefined) => {
    return runCommand("stream", globals, async (ctx) => {
      if (name !== undefined) {
        if (!isValidPendingClName(name)) {
          throw invalidPendingClName(name);
        }
        return switchStream(ctx, name);
      }

      const state = readStreams(ctx.sidecarDir);
      const current = currentStream(state, ctx.wtName);
      const rs = new ResultSet("stream");
      const names = Object.keys(state.streams).sort((a, b) =>
        a === current ? -1 : b === current ? 1 : a < b ? -1 : a > b ? 1 : 0,
      );
      for (const streamName of names) {
        const isCurrent = streamName === current;
        rs.addRecord(
          [
            { tag: "name", value: streamName },
            { tag: "current", value: isCurrent },
          ],
          `${isCurrent ? "* " : "  "}${streamName}`,
        );
      }
      return rs;
    });
  };
}

async function switchStream(
  ctx: { repoRoot: string; sidecarDir: string; wtName: string },
  name: string,
): Promise<ResultSet> {
  const head = readHeadDirect(ctx.repoRoot);
  const state = readStreams(ctx.sidecarDir);
  // Capture the real branch the default stream maps to, the first time this
  // worktree leaves it while still attached.
  const baseBranch = state.defaultBranch ?? (head.ref ? head.ref.replace(/^refs\/heads\//, "") : undefined);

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

  await mutateStreams(ctx.sidecarDir, (s) => {
    if (baseBranch && !s.defaultBranch) {
      s.defaultBranch = baseBranch;
    }
    if (name !== DEFAULT_STREAM && !s.streams[name]) {
      s.streams[name] = { name, createdAt: new Date().toISOString(), tip: head.sha ?? undefined };
    }
    s.current[ctx.wtName] = name;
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
