import { StructuredResult } from "../domain/StructuredResult.js";
import { runCommand } from "../runtime.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { readHeadDirect } from "../git/head.js";
import { pal } from "../git/pal.js";
import { revParse } from "../git/plumbing.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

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
        let base: string | null;
        let tip: string | null;
        if (name === DEFAULT_STREAM) {
          tip = defaultTip;
          base = revParse(`${defaultBranch}@{upstream}`, ctx.repoRoot);
        } else {
          tip = revParse(`refs/sd/streams/${name}`, ctx.repoRoot);
          // For a bound stream, the unpushed stack is what is NOT yet on its
          // remote branch, so measure against that ref (0 after a full publish).
          // When the remote-tracking ref is not present yet, the binding's
          // last pushed tip is the next best base before falling back to the
          // fork-point from default.
          const remoteRef = binding?.remoteBranch
            ? revParse(`${binding.remote ?? "origin"}/${binding.remoteBranch}`, ctx.repoRoot)
            : null;
          base = remoteRef ?? binding?.lastPushedTip ?? mergeBase(ctx.repoRoot, defaultTip, tip);
        }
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

function mergeBase(repoRoot: string, a: string | null, b: string | null): string | null {
  if (!a || !b) {
    return null;
  }
  const r = pal.history.mergeBase(a, b, repoRoot);
  if (r.status !== 0) {
    return null;
  }
  return r.stdout.trim() || null;
}
