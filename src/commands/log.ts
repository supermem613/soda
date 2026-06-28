import { StructuredResult } from "../domain/StructuredResult.js";
import { runCommand } from "../runtime.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { readHeadDirect } from "../git/head.js";
import { git, revParse } from "../git/plumbing.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { resolveStreamPreviewTarget } from "../diff/streamTarget.js";

interface LogCommit {
  sha: string;
  subject: string;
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
      const defaultBranch =
        state.defaultBranch ?? (head.ref ? head.ref.replace(/^refs\/heads\//, "") : "main");
      const defaultTip = revParse(`refs/heads/${defaultBranch}`, ctx.repoRoot);

      const names = Object.keys(state.streams).sort((a, b) =>
        a === current ? -1 : b === current ? 1 : a < b ? -1 : a > b ? 1 : 0,
      );
      const streams: LogStream[] = [];
      for (const name of names) {
        const isCurrent = name === current;
        const binding = name === DEFAULT_STREAM ? undefined : state.streams[name];
        const previewTarget = resolveStreamPreviewTarget({
          repoRoot: ctx.repoRoot,
          streamName: name,
          defaultTip,
          tip: name === DEFAULT_STREAM ? defaultTip : revParse(`refs/sd/streams/${name}`, ctx.repoRoot),
          defaultBaseRef: name === DEFAULT_STREAM ? revParse(`${defaultBranch}@{upstream}`, ctx.repoRoot) : null,
          baseSha: name === DEFAULT_STREAM ? null : (binding as { baseSha?: string | null } | undefined)?.baseSha ?? null,
          remoteBaseRef:
            name === DEFAULT_STREAM || !binding?.remoteBranch
              ? null
              : revParse(`${binding.remote ?? "origin"}/${binding.remoteBranch}`, ctx.repoRoot),
        });
        const base = previewTarget.base;
        const tip = previewTarget.tip;
        const stack = stackCommits(ctx.repoRoot, base, tip);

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

function stackCommits(
  repoRoot: string,
  base: string | null,
  tip: string | null,
): Array<{ sha: string; subject: string }> {
  if (!base || !tip || base === tip) {
    return [];
  }
  // Newest first. NUL-free tab separator between sha and subject.
  const r = git(["log", "--format=%H%x09%s", `${base}..${tip}`], { cwd: repoRoot });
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
