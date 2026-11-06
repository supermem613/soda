import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  createProgressRenderer
} from "./chunk-GYBH2HJU.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  hasConfiguredOrigin,
  runCommand
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_STREAM,
  activeSidequestFor,
  countCommits,
  currentStream,
  fetchUpstream,
  fetchUpstreamAsync,
  isAncestor,
  mutateStreams,
  publishActiveSidequestFor,
  pushFailedMessage,
  pushFfAsync,
  pushForceWithLeaseAsync,
  readStreams,
  revListCount,
  revParse,
  updateStreamPrBinding
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  readHeadDirect
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import {
  isRuntimeNumber,
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/push.ts
function registerPush(globals) {
  return async (branch, cmdOpts) => {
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
async function runPush(ctx, branch, cmdOpts) {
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
  if (cmdOpts.target !== void 0) {
    throw new SodaError({
      sdMessage: "soda: -t is only valid for a named stream.",
      hint: "Start or switch to a named stream with 'sd stream create <name>' or 'sd stream switch <name>', then run 'sd push -t <branch>'."
    });
  }
  if (branch !== void 0) {
    throw new SodaError({
      sdMessage: `soda: 'sd push <branch>' publishes a named stream to a remote branch; you are on the default stream.`,
      hint: "Bind a remote branch with 'sd stream bind origin/<branch>', then run 'sd push'."
    });
  }
  if (!head.ref) {
    throw new SodaError({
      sdMessage: "soda: cannot push on detached HEAD.",
      hint: "Check out a branch with raw git ('git checkout <branch>') or create/switch a named stream with 'sd stream create <name>' or 'sd stream switch <name>'."
    });
  }
  const branchName = head.ref.replace(/^refs\/heads\//, "");
  const binding = streams.streams[DEFAULT_STREAM];
  const remote = cmdOpts.r ?? binding?.remote ?? "origin";
  const target = binding?.remoteBranch ?? branchName;
  if (!hasConfiguredOrigin(ctx, remote)) {
    throw new SodaError({
      sdMessage: "soda: no remote 'origin' configured.",
      hint: "Add a remote, or pass -r <remote> to name one."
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
      write: (chunk) => {
        io.err(chunk);
        return true;
      }
    },
    isTTY: process.stderr.isTTY,
    columns: process.stderr.columns
  });
  try {
    renderer.emit({ command: "push", phase: "push", message: `publishing to ${remote}/${target}`, attempt: 1 });
    const pr = await pushFfAsync(remote, ours, target, ctx.repoRoot);
    if (pr.kind === "retry") {
      throw new SodaError({
        sdMessage: `soda: push to ${remote}/${target} was rejected: the remote has advanced.`,
        hint: "Run sd pull (to keep your commits) or sd sync (to reconcile and publish) first."
      });
    }
    if (pr.kind !== "ok") {
      throw new SodaError({ sdMessage: pushFailedMessage("push", remote, target, pr.stderr) });
    }
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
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
        { tag: "commit", value: ours }
      ],
      `Pushed ${target} to ${remote}/${target} at ${ours}.`
    );
    return rs;
  } finally {
    renderer.done();
  }
}
function pushPerfPayload(result) {
  let published = 0;
  let ahead;
  let behind;
  for (const record of result.records) {
    let status;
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
  const payload = {
    outcome: "success",
    resultRecords: result.records.length,
    published
  };
  if (ahead !== void 0) {
    payload.ahead = ahead;
  }
  if (behind !== void 0) {
    payload.behind = behind;
  }
  return payload;
}
async function publishStream(ctx, stream, branchArg, cmdOpts) {
  const streams = readStreams(ctx.workspaceDir);
  const binding = streams.streams[stream];
  const remote = cmdOpts.r ?? binding?.remote ?? "origin";
  if (!hasConfiguredOrigin(ctx, remote)) {
    throw new SodaError({
      sdMessage: "soda: no remote 'origin' configured.",
      hint: "Add a remote, or pass -r <remote> to name one."
    });
  }
  const target = branchArg ?? binding?.remoteBranch;
  if (!target) {
    throw new SodaError({
      sdMessage: `soda: stream ${stream} is not bound to a remote branch.`,
      hint: "Name a branch to publish to: sd push <branch>."
    });
  }
  const ours = revParse("HEAD", ctx.repoRoot);
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: stream ${stream} has no commits to push.` });
  }
  if (cmdOpts.n) {
    const fr = fetchUpstream(remote, target, ctx.repoRoot);
    if (fr.kind === "fatal") {
      throw new SodaError({
        sdMessage: `soda: sd push: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
        hint: "Check the remote name and network connectivity."
      });
    }
    const remoteTip = fr.kind === "ok" ? fr.tip : null;
    const sameTarget = binding?.remote === remote && binding?.remoteBranch === target;
    let action;
    if (remoteTip === null) {
      action = "create";
    } else if (remoteTip === ours) {
      action = "up-to-date";
    } else if (isAncestor(remoteTip, ours, ctx.repoRoot)) {
      action = "fast-forward";
    } else if (sameTarget && binding?.lastPushedTip && remoteTip === binding.lastPushedTip) {
      action = "lease";
    } else {
      action = "refuse";
    }
    return streamPreview(stream, remote, target, ours, action);
  }
  const io = ctx.globals.host ?? productionHost;
  const renderer = createProgressRenderer({
    err: {
      write: (chunk) => {
        io.err(chunk);
        return true;
      }
    },
    isTTY: process.stderr.isTTY,
    columns: process.stderr.columns
  });
  try {
    renderer.emit({ command: "push", phase: "fetch", message: `fetching ${remote}/${target}`, attempt: 1 });
    const fr = await fetchUpstreamAsync(remote, target, ctx.repoRoot);
    if (fr.kind === "fatal") {
      throw new SodaError({
        sdMessage: `soda: sd push: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
        hint: "Check the remote name and network connectivity."
      });
    }
    const remoteTip = fr.kind === "ok" ? fr.tip : null;
    renderer.emit({ command: "push", phase: "classify", message: `classifying ${remote}/${target}`, attempt: 1 });
    const sameTarget = binding?.remote === remote && binding?.remoteBranch === target;
    let action;
    if (remoteTip === null) {
      action = "create";
    } else if (remoteTip === ours) {
      action = "up-to-date";
    } else if (isAncestor(remoteTip, ours, ctx.repoRoot)) {
      action = "fast-forward";
    } else if (sameTarget && binding?.lastPushedTip && remoteTip === binding.lastPushedTip) {
      action = "lease";
    } else {
      action = "refuse";
    }
    if (action === "refuse") {
      throw new SodaError({
        sdMessage: `soda: ${remote}/${target} has work your stream does not have.`,
        hint: `${pullCmd(remote, target)} to adopt/integrate it first, then push.`
      });
    }
    let pushed;
    if (action === "up-to-date") {
      pushed = { kind: "ok", stderr: "" };
    } else if (action === "lease") {
      renderer.emit({ command: "push", phase: "push", message: `publishing to ${remote}/${target}`, attempt: 1 });
      pushed = await pushForceWithLeaseAsync(
        remote,
        ours,
        target,
        /* SAFETY: asserted as string. */
        remoteTip,
        ctx.repoRoot
      );
      if (pushed.kind === "retry") {
        throw new SodaError({
          sdMessage: `soda: ${remote}/${target} moved since you last pushed; the lease refused the force.`,
          hint: `${pullCmd(remote, target)} to integrate the remote change first, then push.`
        });
      }
    } else {
      renderer.emit({ command: "push", phase: "push", message: `publishing to ${remote}/${target}`, attempt: 1 });
      pushed = await pushFfAsync(remote, ours, target, ctx.repoRoot);
    }
    if (pushed.kind === "retry") {
      throw new SodaError({
        sdMessage: `soda: push to ${remote}/${target} was rejected: the remote advanced.`,
        hint: `${pullCmd(remote, target)} to integrate it first, then push.`
      });
    }
    if (pushed.kind !== "ok") {
      throw new SodaError({ sdMessage: pushFailedMessage("push", remote, target, pushed.stderr) });
    }
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[stream] ?? { name: stream, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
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
        { tag: "commit", value: ours }
      ],
      `Published stream ${stream} to ${remote}/${target} at ${ours}.`
    );
    return rs;
  } finally {
    renderer.done();
  }
}
function pullCmd(remote, target) {
  const flag = remote === "origin" ? "" : `-r ${remote} `;
  return `Run 'sd pull ${flag}${target}'`;
}
function streamPreview(stream, remote, target, ours, action) {
  const upstream = `${remote}/${target}`;
  const text = action === "up-to-date" ? `stream ${stream} is already published to ${upstream}.` : action === "create" ? `sd push would create ${upstream} from stream ${stream} at ${ours}.` : action === "lease" ? `sd push would force-with-lease ${upstream} to the rewritten stream ${stream} tip ${ours}.` : action === "refuse" ? `sd push would be rejected: ${upstream} has work stream ${stream} does not have; ${pullCmd(remote, target).replace(/^Run '/, "run '")} first.` : `sd push would fast-forward ${upstream} to stream ${stream} tip ${ours}.`;
  const rs = new ResultSet("push");
  rs.addRecord(
    [
      { tag: "status", value: "preview" },
      { tag: "stream", value: stream },
      { tag: "branch", value: target },
      { tag: "remote", value: remote },
      { tag: "upstream", value: upstream },
      { tag: "action", value: action }
    ],
    text
  );
  return rs;
}
function previewPush(ctx, branch, remote, ours) {
  const upstreamLabel = `${remote}/${branch}`;
  const rs = new ResultSet("push");
  const fr = fetchUpstream(remote, branch, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd push: git fetch ${remote} ${branch} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity."
    });
  }
  if (fr.kind === "missing") {
    const ahead2 = countCommits("HEAD", ctx.repoRoot);
    rs.addRecord(
      [{ tag: "status", value: "preview" }, { tag: "branch", value: branch }, { tag: "ahead", value: ahead2 }],
      `${upstreamLabel} does not exist yet; sd push would publish ${branch} (${ahead2} commit(s)).`
    );
    return rs;
  }
  const theirs = fr.tip;
  const ahead = theirs ? revListCount(theirs, ours, ctx.repoRoot) : 0;
  const behind = theirs ? revListCount(ours, theirs, ctx.repoRoot) : 0;
  const text = behind > 0 ? `${upstreamLabel} has advanced by ${behind} commit(s); sd push would be rejected. Run sd pull or sd sync first.` : ahead > 0 ? `sd push would publish ${ahead} commit(s) to ${upstreamLabel}.` : `${branch} is already published to ${upstreamLabel}.`;
  rs.addRecord(
    [
      { tag: "status", value: "preview" },
      { tag: "branch", value: branch },
      { tag: "upstream", value: upstreamLabel },
      { tag: "ahead", value: ahead },
      { tag: "behind", value: behind }
    ],
    text
  );
  return rs;
}
export {
  publishStream,
  registerPush
};
