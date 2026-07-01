import { StructuredResult } from "../domain/StructuredResult.js";
import { runCommand } from "../runtime.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { readHeadDirect } from "../git/head.js";
import { pal } from "../git/pal.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { resolveStreamPreviewTarget } from "../diff/streamTarget.js";

interface LogCommit {
  sha: string;
  subject: string;
}

interface StreamBindingState {
  attachedRef?: string;
  branch?: string;
  remote?: string;
  remoteBranch?: string;
}

interface LogStream {
  name: string;
  current: boolean;
  ahead: number;
  remote?: string;
  remoteBranch?: string;
  commits: LogCommit[];
}

/**
 * sd log — the smartlog (Phase A). A Sapling-style view of your streams and
 * their unpushed stacks, rather than the linear submitted-CL list (that stays
 * on `sd changes`). For each stream it reports the commits it is ahead of its
 * base: the upstream for the `default` stream, the fork point (merge-base with
 * the default branch) for a named stream. The current stream is marked.
 *
 * Each stream nests its unpushed stack: `data.streams[].commits[]`.
 */
export function registerLog(globals: SdGlobalOpts) {
  return async () => {
    return runCommand("log", globals, async (ctx) => {
      const state = readStreams(ctx.workspaceDir);
      const current = currentStream(state, ctx.wtName);
      const head = readHeadDirect(ctx.repoRoot);
      const defaultIdentity = resolveLogStreamIdentity(state, DEFAULT_STREAM, head);
      const defaultBranch =
        state.defaultBranch ?? defaultIdentity.branch ?? (head.ref ? head.ref.replace(/^refs\/heads\//, "") : "main");
      const defaultRef = ensureLogRef(defaultIdentity.attachedRef ?? defaultBranch);
      const defaultTip = pal.history.revParse(defaultRef ?? "refs/heads/main", ctx.repoRoot);

      const names = Object.keys(state.streams).sort((a, b) =>
        a === current ? -1 : b === current ? 1 : a < b ? -1 : a > b ? 1 : 0,
      );
      const streams: LogStream[] = [];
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
          defaultBaseRef: name === DEFAULT_STREAM ? pal.history.revParse(`${defaultBranch}@{upstream}`, ctx.repoRoot) : null,
          baseSha: name === DEFAULT_STREAM ? null : (binding as { baseSha?: string | null } | undefined)?.baseSha ?? null,
          remoteBaseRef: remoteRef ?? binding?.lastPushedTip ?? null,
        });
        const base = previewTarget.base;
        const resolvedTip = previewTarget.tip;
        const stack = stackCommits(ctx.repoRoot, base, resolvedTip);

        const stream: LogStream = {
          name,
          current: isCurrent,
          ahead: stack.length,
          commits: stack.map((c) => ({ sha: c.sha, subject: c.subject })),
        };
        if (binding?.remoteBranch) {
          stream.remote = binding.remote ?? "origin";
          stream.remoteBranch = binding.remoteBranch;
        }
        streams.push(stream);
      }
      return new StructuredResult("log", { streams });
    });
  };
}

function resolveLogStreamIdentity(
  streamsState: ReturnType<typeof readStreams>,
  stream: string,
  head: ReturnType<typeof readHeadDirect>,
): { branch: string | null; attachedRef: string | null } {
  const binding = streamsState.streams[stream] as StreamBindingState | undefined;
  const attachedRef = binding?.attachedRef ?? binding?.branch ?? (stream === DEFAULT_STREAM && head.ref ? head.ref.replace(/^refs\/heads\//, "") : null);
  const normalized = attachedRef ? attachedRef.replace(/^refs\/heads\//, "") : null;
  return {
    branch: normalized,
    attachedRef: normalized,
  };
}

function ensureLogRef(ref: string | null | undefined): string | null {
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
  // Newest first. NUL-free tab separator between sha and subject.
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
