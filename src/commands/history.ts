import { StructuredResult } from "../domain/StructuredResult.js";
import { runReadCommand } from "../runtime.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { readHeadDirect } from "../git/head.js";
import { pal } from "../git/pal.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { resolveStreamPreviewTarget } from "../diff/streamTarget.js";
import { resolveBindingRemoteTip } from "../workspace/remoteTip.js";
import { isObjectOrNull } from "../domain/runtime-type.js";

interface HistoryCommit {
  sha: string;
  subject: string;
}

interface StreamBindingState {
  attachedRef?: string;
  branch?: string;
  remote?: string;
  remoteBranch?: string;
  lastPushedTip?: string;
  pr?: {
    sourceRef?: string;
    targetRef?: string;
    lastSeenRemoteTip?: string;
  };
}

interface HistoryStream {
  name: string;
  current: boolean;
  ahead: number;
  remote?: string;
  remoteBranch?: string;
  pr?: {
    sourceRef?: string;
    targetRef?: string;
    lastSeenRemoteTip?: string;
  };
  commits: HistoryCommit[];
}

export interface SubmittedHistoryEntry {
  cl: string;
  date: string;
  user: string;
  description: string;
}

/**
 * sd history — a consolidated history view with smartlog streams and a bounded
 * tail of submitted changes.
 */
export function registerHistory(globals: SdGlobalOpts) {
  return async (...args: unknown[]) => {
    const { cmdOpts } = extractHistoryArgs(args);
    return runReadCommand("history", globals, async (ctx) => {
      const state = readStreams(ctx.workspaceDir);
      const current = currentStream(state, ctx.wtName);
      const head = readHeadDirect(ctx.repoRoot);
      const defaultIdentity = resolveHistoryStreamIdentity(state, DEFAULT_STREAM, head);
      const defaultBranch =
        state.defaultBranch ?? defaultIdentity.branch ?? (head.ref ? head.ref.replace(/^refs\/heads\//, "") : "main");
      const defaultRef = ensureHistoryRef(defaultIdentity.attachedRef ?? defaultBranch);
      const defaultTip = pal.history.revParse(defaultRef ?? "refs/heads/main", ctx.repoRoot);

      const names = Object.keys(state.streams).sort((a, b) =>
        a === current ? -1 : b === current ? 1 : a < b ? -1 : a > b ? 1 : 0,
      );
      const streams: HistoryStream[] = [];
      for (const name of names) {
        const isCurrent = name === current;
        const binding = name === DEFAULT_STREAM ? undefined : state.streams[name];
        const tip = name === DEFAULT_STREAM ? defaultTip : pal.history.revParse(`refs/sd/streams/${name}`, ctx.repoRoot);
        const remoteRef =
          name !== DEFAULT_STREAM && binding?.remoteBranch
            ? pal.history.revParse(`${binding.remote ?? "origin"}/${binding.remoteBranch}`, ctx.repoRoot)
            : null;
        const previewTarget = resolveStreamPreviewTarget({
          repoRoot: ctx.repoRoot,
          streamName: name,
          defaultTip,
          tip,
          defaultBaseRef:
            name === DEFAULT_STREAM
              ? (resolveBindingRemoteTip(ctx.repoRoot, /* SAFETY: asserted as StreamBindingState | undefined. */ state.streams[DEFAULT_STREAM] as StreamBindingState | undefined) ??
                  pal.history.revParse(`${defaultBranch}@{upstream}`, ctx.repoRoot))
              : null,
          baseSha: name === DEFAULT_STREAM ? null : (/* SAFETY: asserted as { baseSha?: string | null } | undefined. */ binding as { baseSha?: string | null } | undefined)?.baseSha ?? null,
          remoteBaseRef: remoteRef ?? binding?.lastPushedTip ?? null,
        });
        const base = previewTarget.base;
        const resolvedTip = previewTarget.tip;
        const stack = stackCommits(ctx.repoRoot, base, resolvedTip);

        const stream: HistoryStream = {
          name,
          current: isCurrent,
          ahead: stack.length,
          commits: stack.map((c) => ({ sha: c.sha, subject: c.subject })),
        };
        if (binding?.remoteBranch) {
          stream.remote = binding.remote ?? "origin";
          stream.remoteBranch = binding.remoteBranch;
          if (binding.pr) {
            stream.pr = {
              sourceRef: binding.pr.sourceRef,
              targetRef: binding.pr.targetRef,
              lastSeenRemoteTip: binding.pr.lastSeenRemoteTip,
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

type ExtractHistoryArgsResultContract = { cmdOpts: { m?: string } };
function extractHistoryArgs(args: unknown[]): ExtractHistoryArgsResultContract {
  if (args.length >= 2 && Array.isArray(args[0]) && isObjectOrNull(args[1]) && args[1] !== null) {
    type AssertionContract = { m?: string };
return { cmdOpts: /* SAFETY: asserted as AssertionContract. */ args[1] as AssertionContract };
  }
  if (args.length >= 1 && isObjectOrNull(args[0]) && args[0] !== null && !Array.isArray(args[0])) {
    type AssertionContract2 = { m?: string };
return { cmdOpts: /* SAFETY: asserted as AssertionContract2. */ args[0] as AssertionContract2 };
  }
  return { cmdOpts: {} };
}

type ResolveHistoryStreamIdentityResultContract = { branch: string | null; attachedRef: string | null };
function resolveHistoryStreamIdentity(
  streamsState: ReturnType<typeof readStreams>,
  stream: string,
  head: ReturnType<typeof readHeadDirect>,
): ResolveHistoryStreamIdentityResultContract {
  const binding = /* SAFETY: asserted as StreamBindingState | undefined. */ streamsState.streams[stream] as StreamBindingState | undefined;
  const attachedRef = binding?.attachedRef ?? binding?.branch ?? (stream === DEFAULT_STREAM && head.ref ? head.ref.replace(/^refs\/heads\//, "") : null);
  const normalized = attachedRef ? attachedRef.replace(/^refs\/heads\//, "") : null;
  return {
    branch: normalized,
    attachedRef: normalized,
  };
}

function ensureHistoryRef(ref: string | null | undefined): string | null {
  if (!ref) {
    return null;
  }
  return ref.startsWith("refs/") ? ref : `refs/heads/${ref}`;
}

function stackCommits(
  repoRoot: string,
  base: string | null,
  tip: string | null,
): Array<{ sha: string; subject: string }> {
  if (!base || !tip || base === tip) {
    return [];
  }
  const r = pal.commit.logFormat(["--format=%H%x09%s", `${base}..${tip}`], repoRoot);
  if (r.status !== 0) {
    return [];
  }
  return r.stdout
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => {
      const i = line.indexOf("\t");
      return i < 0 ? { sha: line, subject: "" } : { sha: line.slice(0, i), subject: line.slice(i + 1) };
    });
}

/**
 * Enumerate the bounded tail of submitted (git-committed) changes for a repo,
 * newest first, in the same shape the `sd history` payload uses. Exported so
 * the vdiff history source provider can reuse the exact enumeration instead of
 * duplicating the git log format.
 */
export function listSubmittedHistory(repoRoot: string, max = 25): SubmittedHistoryEntry[] {
  const r = pal.commit.logFormat(
    [`-${max}`, "--pretty=format:%H%x09%s%x09%ad%x09%an%x09%ae", "--date=iso-strict"],
    repoRoot,
  );
  if (r.status !== 0) {
    return [];
  }
  const submitted: SubmittedHistoryEntry[] = [];
  for (const line of r.stdout.split(/\r?\n/)) {
    if (!line) {
      continue;
    }
    const [sha, subj, when, an] = line.split("\t");
    submitted.push({
      cl: sha,
      date: when,
      user: an,
      description: subj,
    });
  }
  return submitted;
}
