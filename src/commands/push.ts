import { createProgressRenderer } from "../cli/progress.js";
import { ResultSet } from "../domain/ResultSet.js";
import { isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";
import { runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { readHeadDirect } from "../git/head.js";
import { pushFfAsync, pushForceWithLeaseAsync, pushFailedMessage, fetchUpstream,
  fetchUpstreamAsync } from "../git/divergence.js";
import { productionHost } from "../platform/host.js";
import { revParse, revListCount, countCommits, isAncestor, remoteRefTip } from "../git/plumbing.js";
import { readStreams, currentStream, mutateStreams, updateStreamPrBinding } from "../workspace/streams.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import { hasConfiguredOrigin, type SdContext } from "../context.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { activeSidequestFor, publishActiveSidequestFor } from "../sidequest/active.js";

/**
 * sd push [<remote-branch>] [-r <remote>] [-n] — publish the current stream.
 *
 * This is the publish half of `sd sync`. It does not fetch or reconcile.
 * Unrewritten streams use a fast-forward push. A published named stream that
 * was rewritten uses a protected force-with-lease update. A rejected update
 * means the remote advanced, so push fails loudly and tells the user to run
 * `sd pull` or `sd sync` first. Every other failure surfaces git's real stderr
 * rather than retrying.
 *
 *   -r  remote name (default origin).
 *   -n  preview. Reports how many commits would be pushed without pushing.
 */
export function registerPush(globals: SdGlobalOpts) {
  return async (branch: string | undefined, cmdOpts: { r?: string; n?: boolean; target?: string }) => {
    return runCommand("push", globals, async (ctx) => {
      const perf = ctx.globals.perf;
      if (!perf) {
        return runPush(ctx, branch, cmdOpts);
      }
      const phaseName = "push:publish";
      perf.startSpan(phaseName);
      try {
        const result = await runPush(ctx, branch, cmdOpts);
        perf.endSpan(phaseName, pushPerfPayload(result));
        return result;
      } catch (error) {
        perf.endSpan(phaseName, { outcome: "error" });
        throw error;
      }
    });
  };
}

async function runPush(
  ctx: SdContext,
  branch: string | undefined,
  cmdOpts: { r?: string; n?: boolean; target?: string },
): Promise<ResultSet> {
      // On a named stream (detached HEAD at refs/sd/streams/<name>), push
      // publishes the stream tip to a bound remote BRANCH, not the current git
      // branch. The default stream uses its own binding metadata when present,
      // otherwise it falls back to the current branch name.
      const streams = readStreams(ctx.workspaceDir);
      const stream = currentStream(streams, ctx.wtName);
      if (stream !== DEFAULT_STREAM) {
        const sidequest = activeSidequestFor(ctx.repoRoot, ctx.wtName, ctx.homeDir);
        const result = await publishStream(ctx, stream, branch, cmdOpts);
        if (!cmdOpts.n && sidequest?.state === "active") {
          await publishActiveSidequestFor(ctx.repoRoot, ctx.wtName, ctx.homeDir);
        }
        return result;
      }

      const head = readHeadDirect(ctx.repoRoot);
      if (cmdOpts.target !== undefined) {
        throw new SodaError({
          sdMessage: "soda: -t is only valid for a named stream.",
          hint: "Start or switch to a named stream with 'sd stream create <name>' or 'sd stream switch <name>', then run 'sd push -t <branch>'.",
        });
      }
      // The default stream is the real branch. A branch positional only means a
      // remote-branch binding, which is a named-stream concept; reject it here
      // rather than silently ignore the user's explicit input.
      if (branch !== undefined) {
        throw new SodaError({
          sdMessage: `soda: 'sd push <branch>' publishes a named stream to a remote branch; you are on the default stream.`,
          hint: "Bind a remote branch with 'sd stream bind origin/<branch>', then run 'sd push'.",
        });
      }
      if (!head.ref) {
        throw new SodaError({
          sdMessage: "soda: cannot push on detached HEAD.",
          hint: "Check out a branch with raw git ('git checkout <branch>') or create/switch a named stream with 'sd stream create <name>' or 'sd stream switch <name>'.",
        });
      }
      const branchName = head.ref.replace(/^refs\/heads\//, "");
      const binding = streams.streams[DEFAULT_STREAM];
      const remote = cmdOpts.r ?? binding?.remote ?? "origin";
      const target = binding?.remoteBranch ?? branchName;

      if (!hasConfiguredOrigin(ctx, remote)) {
        throw new SodaError({
          sdMessage: "soda: no remote 'origin' configured.",
          hint: "Add a remote, or pass -r <remote> to name one.",
        });
      }

      const ours = revParse("HEAD", ctx.repoRoot);
      if (!ours) {
        throw new SodaError({ sdMessage: `soda: branch ${branchName} has no commits to push.` });
      }

      if (cmdOpts.n) {
        return previewPush(ctx, target, remote, ours);
      }

      const io = ctx.globals.host ?? productionHost;
      const renderer = createProgressRenderer({
        err: {
          write: (chunk: string) => {
            io.err(chunk);
            return true;
          },
        },
        isTTY: process.stderr.isTTY,
        columns: process.stderr.columns,
      });
      try {
        renderer.emit({ command: "push", phase: "push", message: `publishing to ${remote}/${target}`, attempt: 1 });
        // Tracking refs can be stale even when this push is already up to date.
        const remoteTip = remoteRefTip(remote, `refs/heads/${target}`, ctx.repoRoot);
        const pr = await pushFfAsync(remote, ours, target, ctx.repoRoot);
        if (pr.kind === "retry") {
          throw new SodaError({
            sdMessage: `soda: push to ${remote}/${target} was rejected: the remote has advanced.`,
            hint: "Run sd pull (to keep your commits) or sd sync (to reconcile and publish) first.",
          });
        }
        if (pr.kind !== "ok") {
          throw new SodaError({ sdMessage: pushFailedMessage("push", remote, target, pr.stderr) });
        }

        await mutateStreams(ctx.workspaceDir, (s) => {
          const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: new Date().toISOString() };
          st.remote = remote;
          st.remoteBranch = target;
          st.lastPushedTip = ours;
          updateStreamPrBinding(st, target, s.defaultBranch, ours);
          s.streams[DEFAULT_STREAM] = st;
        });

        const rs = new ResultSet("push");
        rs.addRecord(
          [
            { tag: "status", value: "published" },
            { tag: "branch", value: target },
            { tag: "remote", value: remote },
            { tag: "upstream", value: `${remote}/${target}` },
            { tag: "commit", value: ours },
            { tag: "pushed", value: remoteTip ? revListCount(remoteTip, ours, ctx.repoRoot) : countCommits(ours, ctx.repoRoot) },
          ],
          `Pushed ${target} to ${remote}/${target} at ${ours}.`,
        );
        return rs;
      } finally {
        renderer.done();
      }
}

interface PushPerfPayload {
  outcome: "success";
  resultRecords: number;
  published: number;
  ahead?: number;
  behind?: number;
}

function pushPerfPayload(result: ResultSet): PushPerfPayload {
  let published = 0;
  let ahead: number | undefined;
  let behind: number | undefined;
  for (const record of result.records) {
    let status: string | undefined;
    for (const field of record.fields) {
      if (field.tag === "status" && isRuntimeString(field.value)) {
        status = field.value;
      } else if (field.tag === "ahead" && isRuntimeNumber(field.value)) {
        ahead = (ahead ?? 0) + field.value;
      } else if (field.tag === "behind" && isRuntimeNumber(field.value)) {
        behind = (behind ?? 0) + field.value;
      }
    }
    if (status === "published") {
      published += 1;
    }
  }
  const payload: PushPerfPayload = {
    outcome: "success",
    resultRecords: result.records.length,
    published,
  };
  if (ahead !== undefined) {
    payload.ahead = ahead;
  }
  if (behind !== undefined) {
    payload.behind = behind;
  }
  return payload;
}

/**
 * Publish a named stream to its bound remote branch. `sd push <branch>`
 * binds the stream to `<branch>` and publishes the stream tip there; bare
 * `sd push` publishes to the already-bound branch. Push never reconciles: it
 * creates the branch or fast-forwards, and refuses a diverged branch by pointing
 * at `sd pull` to adopt/integrate first.
 */
export async function publishStream(
  ctx: SdContext,
  stream: string,
  branchArg: string | undefined,
  cmdOpts: { r?: string; n?: boolean; target?: string },
): Promise<ResultSet> {
  const streams = readStreams(ctx.workspaceDir);
  const binding = streams.streams[stream];
  const remote = cmdOpts.r ?? binding?.remote ?? "origin";

  if (!hasConfiguredOrigin(ctx, remote)) {
    throw new SodaError({
      sdMessage: "soda: no remote 'origin' configured.",
      hint: "Add a remote, or pass -r <remote> to name one.",
    });
  }

  const target = branchArg ?? binding?.remoteBranch;
  if (!target) {
    throw new SodaError({
      sdMessage: `soda: stream ${stream} is not bound to a remote branch.`,
      hint: "Name a branch to publish to: sd push <branch>.",
    });
  }

  const ours = revParse("HEAD", ctx.repoRoot);
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: stream ${stream} has no commits to push.` });
  }

  // Learn the remote branch tip. Push never reconciles: it creates the branch,
  // fast-forwards, or force-with-leases a purely local rewrite. Any other
  // divergence is the remote moving under us, which only `sd pull` resolves.
  if (cmdOpts.n) {
    const fr = fetchUpstream(remote, target, ctx.repoRoot);
    if (fr.kind === "fatal") {
      throw new SodaError({
        sdMessage: `soda: sd push: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
        hint: "Check the remote name and network connectivity.",
      });
    }
    const remoteTip = fr.kind === "ok" ? fr.tip : null;

    // The lease is only safe for the SAME bound target: a different remote/branch
    // could coincidentally sit at the old anchor SHA. Retargets and first publishes
    // to an existing branch never take the lease path.
    const sameTarget = binding?.remote === remote && binding?.remoteBranch === target;

    let action: StreamPushAction;
    if (remoteTip === null) {
      action = "create";
    } else if (remoteTip === ours) {
      action = "up-to-date";
    } else if (isAncestor(remoteTip, ours, ctx.repoRoot)) {
      action = "fast-forward";
    } else if (sameTarget && binding?.lastPushedTip && remoteTip === binding.lastPushedTip) {
      action = "lease";
    } else {
      // The remote has work our stream does not have: never clobber.
      action = "refuse";
    }

    return streamPreview(stream, remote, target, ours, action);
  }

  const io = ctx.globals.host ?? productionHost;
  const renderer = createProgressRenderer({
    err: {
      write: (chunk: string) => {
        io.err(chunk);
        return true;
      },
    },
    isTTY: process.stderr.isTTY,
    columns: process.stderr.columns,
  });
  try {
    renderer.emit({ command: "push", phase: "fetch", message: `fetching ${remote}/${target}`, attempt: 1 });
    const fr = await fetchUpstreamAsync(remote, target, ctx.repoRoot);
    if (fr.kind === "fatal") {
      throw new SodaError({
        sdMessage: `soda: sd push: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
        hint: "Check the remote name and network connectivity.",
      });
    }
    const remoteTip = fr.kind === "ok" ? fr.tip : null;

    renderer.emit({ command: "push", phase: "classify", message: `classifying ${remote}/${target}`, attempt: 1 });

    // The lease is only safe for the SAME bound target: a different remote/branch
    // could coincidentally sit at the old anchor SHA. Retargets and first publishes
    // to an existing branch never take the lease path.
    const sameTarget = binding?.remote === remote && binding?.remoteBranch === target;

    let action: StreamPushAction;
    if (remoteTip === null) {
      action = "create";
    } else if (remoteTip === ours) {
      action = "up-to-date";
    } else if (isAncestor(remoteTip, ours, ctx.repoRoot)) {
      action = "fast-forward";
    } else if (sameTarget && binding?.lastPushedTip && remoteTip === binding.lastPushedTip) {
      action = "lease";
    } else {
      // The remote has work our stream does not have: never clobber.
      action = "refuse";
    }

    if (action === "refuse") {
      throw new SodaError({
        sdMessage: `soda: ${remote}/${target} has work your stream does not have.`,
        hint: `${pullCmd(remote, target)} to adopt/integrate it first, then push.`,
      });
    }

    type PushedValueContract = { kind: "ok" | "retry" | "fatal"; stderr: string };
let pushed: PushedValueContract;
    if (action === "up-to-date") {
      pushed = { kind: "ok", stderr: "" };
    } else if (action === "lease") {
      renderer.emit({ command: "push", phase: "push", message: `publishing to ${remote}/${target}`, attempt: 1 });
      pushed = await pushForceWithLeaseAsync(remote, ours, target, /* SAFETY: asserted as string. */ remoteTip as string, ctx.repoRoot);
      if (pushed.kind === "retry") {
        throw new SodaError({
          sdMessage: `soda: ${remote}/${target} moved since you last pushed; the lease refused the force.`,
          hint: `${pullCmd(remote, target)} to integrate the remote change first, then push.`,
        });
      }
    } else {
      renderer.emit({ command: "push", phase: "push", message: `publishing to ${remote}/${target}`, attempt: 1 });
      pushed = await pushFfAsync(remote, ours, target, ctx.repoRoot);
    }

    if (pushed.kind === "retry") {
      throw new SodaError({
        sdMessage: `soda: push to ${remote}/${target} was rejected: the remote advanced.`,
        hint: `${pullCmd(remote, target)} to integrate it first, then push.`,
      });
    }
    if (pushed.kind !== "ok") {
      throw new SodaError({ sdMessage: pushFailedMessage("push", remote, target, pushed.stderr) });
    }

    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[stream] ?? { name: stream, createdAt: new Date().toISOString() };
      st.remote = remote;
      st.remoteBranch = target;
      st.lastPushedTip = ours;
      updateStreamPrBinding(st, target, s.defaultBranch, ours, cmdOpts.target);
      s.streams[stream] = st;
    });

    const rs = new ResultSet("push");
    rs.addRecord(
      [
        { tag: "status", value: "published" },
        { tag: "stream", value: stream },
        { tag: "branch", value: target },
        { tag: "remote", value: remote },
        { tag: "upstream", value: `${remote}/${target}` },
        { tag: "commit", value: ours },
        { tag: "pushed", value: remoteTip ? revListCount(remoteTip, ours, ctx.repoRoot) : countCommits(ours, ctx.repoRoot) },
      ],
      `Published stream ${stream} to ${remote}/${target} at ${ours}.`,
    );
    return rs;
  } finally {
    renderer.done();
  }
}

/** Plan for a stream push, classified once and consumed by preview and execute. */
type StreamPushAction = "create" | "up-to-date" | "fast-forward" | "lease" | "refuse";

/** The `sd pull` command string to recover, carrying a non-default remote. */
function pullCmd(remote: string, target: string): string {
  const flag = remote === "origin" ? "" : `-r ${remote} `;
  return `Run 'sd pull ${flag}${target}'`;
}

/** Preview record for `sd push -n` on a named stream. Mutates nothing. */
function streamPreview(
  stream: string,
  remote: string,
  target: string,
  ours: string,
  action: StreamPushAction,
): ResultSet {
  const upstream = `${remote}/${target}`;
  const text =
    action === "up-to-date"
      ? `stream ${stream} is already published to ${upstream}.`
      : action === "create"
        ? `sd push would create ${upstream} from stream ${stream} at ${ours}.`
        : action === "lease"
          ? `sd push would force-with-lease ${upstream} to the rewritten stream ${stream} tip ${ours}.`
          : action === "refuse"
            ? `sd push would be rejected: ${upstream} has work stream ${stream} does not have; ${pullCmd(remote, target).replace(/^Run '/, "run '")} first.`
            : `sd push would fast-forward ${upstream} to stream ${stream} tip ${ours}.`;
  const rs = new ResultSet("push");
  rs.addRecord(
    [
      { tag: "status", value: "preview" },
      { tag: "stream", value: stream },
      { tag: "branch", value: target },
      { tag: "remote", value: remote },
      { tag: "upstream", value: upstream },
      { tag: "action", value: action },
    ],
    text,
  );
  return rs;
}

function previewPush(ctx: SdContext, branch: string, remote: string, ours: string): ResultSet {
  const upstreamLabel = `${remote}/${branch}`;
  const rs = new ResultSet("push");
  const fr = fetchUpstream(remote, branch, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd push: git fetch ${remote} ${branch} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity.",
    });
  }
  if (fr.kind === "missing") {
    const ahead = countCommits("HEAD", ctx.repoRoot);
    rs.addRecord(
      [{ tag: "status", value: "preview" }, { tag: "branch", value: branch }, { tag: "ahead", value: ahead }],
      `${upstreamLabel} does not exist yet; sd push would publish ${branch} (${ahead} commit(s)).`,
    );
    return rs;
  }
  const theirs = fr.tip;
  const ahead = theirs ? revListCount(theirs, ours, ctx.repoRoot) : 0;
  const behind = theirs ? revListCount(ours, theirs, ctx.repoRoot) : 0;
  const text =
    behind > 0
      ? `${upstreamLabel} has advanced by ${behind} commit(s); sd push would be rejected. Run sd pull or sd sync first.`
      : ahead > 0
        ? `sd push would publish ${ahead} commit(s) to ${upstreamLabel}.`
        : `${branch} is already published to ${upstreamLabel}.`;
  rs.addRecord(
    [
      { tag: "status", value: "preview" },
      { tag: "branch", value: branch },
      { tag: "upstream", value: upstreamLabel },
      { tag: "ahead", value: ahead },
      { tag: "behind", value: behind },
    ],
    text,
  );
  return rs;
}
