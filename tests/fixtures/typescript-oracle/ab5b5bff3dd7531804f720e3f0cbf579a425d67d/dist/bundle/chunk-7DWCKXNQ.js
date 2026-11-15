import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  resolveBindingRemoteTip
} from "./chunk-DFFV43ST.js";
import {
  resolveStreamPreviewTarget
} from "./chunk-PRZARC2A.js";
import {
  runReadCommand
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_STREAM,
  currentStream,
  pal,
  readStreams
} from "./chunk-EV4QPXXP.js";
import {
  readHeadDirect
} from "./chunk-5OFI3CXK.js";
import {
  StructuredResult
} from "./chunk-RV4J47W2.js";
import {
  isObjectOrNull
} from "./chunk-2XO6535U.js";

// src/commands/history.ts
function registerHistory(globals) {
  return async (...args) => {
    const { cmdOpts } = extractHistoryArgs(args);
    return runReadCommand("history", globals, async (ctx) => {
      const state = readStreams(ctx.workspaceDir);
      const current = currentStream(state, ctx.wtName);
      const head = readHeadDirect(ctx.repoRoot);
      const defaultIdentity = resolveHistoryStreamIdentity(state, DEFAULT_STREAM, head);
      const defaultBranch = state.defaultBranch ?? defaultIdentity.branch ?? (head.ref ? head.ref.replace(/^refs\/heads\//, "") : "main");
      const defaultRef = ensureHistoryRef(defaultIdentity.attachedRef ?? defaultBranch);
      const defaultTip = pal.history.revParse(defaultRef ?? "refs/heads/main", ctx.repoRoot);
      const names = Object.keys(state.streams).sort(
        (a, b) => a === current ? -1 : b === current ? 1 : a < b ? -1 : a > b ? 1 : 0
      );
      const streams = [];
      for (const name of names) {
        const isCurrent = name === current;
        const binding = name === DEFAULT_STREAM ? void 0 : state.streams[name];
        const tip = name === DEFAULT_STREAM ? defaultTip : pal.history.revParse(`refs/sd/streams/${name}`, ctx.repoRoot);
        const remoteRef = name !== DEFAULT_STREAM && binding?.remoteBranch ? pal.history.revParse(`${binding.remote ?? "origin"}/${binding.remoteBranch}`, ctx.repoRoot) : null;
        const previewTarget = resolveStreamPreviewTarget({
          repoRoot: ctx.repoRoot,
          streamName: name,
          defaultTip,
          tip,
          defaultBaseRef: name === DEFAULT_STREAM ? resolveBindingRemoteTip(
            ctx.repoRoot,
            /* SAFETY: asserted as StreamBindingState | undefined. */
            state.streams[DEFAULT_STREAM]
          ) ?? pal.history.revParse(`${defaultBranch}@{upstream}`, ctx.repoRoot) : null,
          baseSha: name === DEFAULT_STREAM ? null : (
            /* SAFETY: asserted as { baseSha?: string | null } | undefined. */
            binding?.baseSha ?? null
          ),
          remoteBaseRef: remoteRef ?? binding?.lastPushedTip ?? null
        });
        const base = previewTarget.base;
        const resolvedTip = previewTarget.tip;
        const stack = stackCommits(ctx.repoRoot, base, resolvedTip);
        const stream = {
          name,
          current: isCurrent,
          ahead: stack.length,
          commits: stack.map((c) => ({ sha: c.sha, subject: c.subject }))
        };
        if (binding?.remoteBranch) {
          stream.remote = binding.remote ?? "origin";
          stream.remoteBranch = binding.remoteBranch;
          if (binding.pr) {
            stream.pr = {
              sourceRef: binding.pr.sourceRef,
              targetRef: binding.pr.targetRef,
              lastSeenRemoteTip: binding.pr.lastSeenRemoteTip
            };
          }
        }
        streams.push(stream);
      }
      const max = cmdOpts.m ? parseInt(cmdOpts.m, 10) : 25;
      const submitted = listSubmittedHistory(ctx.repoRoot, max);
      return new StructuredResult("history", { streams, submitted });
    });
  };
}
function extractHistoryArgs(args) {
  if (args.length >= 2 && Array.isArray(args[0]) && isObjectOrNull(args[1]) && args[1] !== null) {
    return { cmdOpts: (
      /* SAFETY: asserted as AssertionContract. */
      args[1]
    ) };
  }
  if (args.length >= 1 && isObjectOrNull(args[0]) && args[0] !== null && !Array.isArray(args[0])) {
    return { cmdOpts: (
      /* SAFETY: asserted as AssertionContract2. */
      args[0]
    ) };
  }
  return { cmdOpts: {} };
}
function resolveHistoryStreamIdentity(streamsState, stream, head) {
  const binding = (
    /* SAFETY: asserted as StreamBindingState | undefined. */
    streamsState.streams[stream]
  );
  const attachedRef = binding?.attachedRef ?? binding?.branch ?? (stream === DEFAULT_STREAM && head.ref ? head.ref.replace(/^refs\/heads\//, "") : null);
  const normalized = attachedRef ? attachedRef.replace(/^refs\/heads\//, "") : null;
  return {
    branch: normalized,
    attachedRef: normalized
  };
}
function ensureHistoryRef(ref) {
  if (!ref) {
    return null;
  }
  return ref.startsWith("refs/") ? ref : `refs/heads/${ref}`;
}
function stackCommits(repoRoot, base, tip) {
  if (!base || !tip || base === tip) {
    return [];
  }
  const r = pal.commit.logFormat(["--format=%H%x09%s", `${base}..${tip}`], repoRoot);
  if (r.status !== 0) {
    return [];
  }
  return r.stdout.split(/\r?\n/).filter(Boolean).map((line) => {
    const i = line.indexOf("	");
    return i < 0 ? { sha: line, subject: "" } : { sha: line.slice(0, i), subject: line.slice(i + 1) };
  });
}
function listSubmittedHistory(repoRoot, max = 25) {
  const r = pal.commit.logFormat(
    [`-${max}`, "--pretty=format:%H%x09%s%x09%ad%x09%an%x09%ae", "--date=iso-strict"],
    repoRoot
  );
  if (r.status !== 0) {
    return [];
  }
  const submitted = [];
  for (const line of r.stdout.split(/\r?\n/)) {
    if (!line) {
      continue;
    }
    const [sha, subj, when, an] = line.split("	");
    submitted.push({
      cl: sha,
      date: when,
      user: an,
      description: subj
    });
  }
  return submitted;
}

export {
  registerHistory,
  listSubmittedHistory
};
