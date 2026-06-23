import { ResultSet } from "../domain/ResultSet.js";
import { runCommand, repoRelative } from "../runtime.js";
import { git } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { readPending } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { addConflictRecords } from "./conflictView.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { ownedChunksLabel } from "../chunks/display.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd status — the agentic daily-loop centerpiece. One unified view of the
 * working tree: current branch, divergence from upstream, and every opened
 * file grouped by the changelist that owns it. The workspace is kept in sync
 * with the git working tree by auto-discovery (run in buildContext before
 * this command), so status reads existing state and never mutates anything.
 *
 * The JSON `data` array is self-describing: each record carries a `kind`
 * discriminator (`branch` for the summary, `file` for an opened file) so an
 * agent can consume the mixed array without positional assumptions.
 */
export function registerStatus(globals: SdGlobalOpts) {
  return async () => {
    return runCommand("status", globals, async (ctx) => {
      const head = readHeadDirect(ctx.repoRoot);
      const branch = head.ref ? head.ref.replace(/^refs\/heads\//, "") : "(detached)";
      const streamsState = readStreams(ctx.workspaceDir);
      const stream = currentStream(streamsState, ctx.wtName);
      const onStream = stream !== DEFAULT_STREAM;
      // On a bound stream the upstream IS its remote branch (HEAD is detached, so
      // git's @{upstream} does not apply); show that binding and measure against it.
      const binding = onStream ? streamsState.streams[stream] : undefined;
      const upstream = binding?.remoteBranch
        ? `${binding.remote ?? "origin"}/${binding.remoteBranch}`
        : detectUpstream(ctx.repoRoot);
      const { ahead, behind } = upstream ? aheadBehind(ctx.repoRoot, upstream) : { ahead: 0, behind: 0 };

      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      const files: Array<{ cl: string; action: string; path: string; depotPath: string; workspacePath: string; type: string }> = [];
      for (const [cl, ch] of Object.entries(pending.changelists)) {
        for (const f of ch.files) {
          files.push({
            cl,
            action: f.action,
            path: repoRelative(f.workspacePath, ctx),
            depotPath: f.depotPath,
            workspacePath: f.workspacePath,
            type: f.type,
          });
        }
      }
      const carried = readConflicts(ctx.workspaceDir, ctx.wtName).conflicts;
      const clean = files.length === 0 && carried.length === 0;

      const rs = new ResultSet("status");

      const summaryLines: string[] = [];
      summaryLines.push(onStream ? `On stream ${stream}` : `On branch ${branch}`);
      summaryLines.push(`HEAD ${head.sha ? head.sha.slice(0, 12) : "<unborn>"}`);
      if (upstream) {
        summaryLines.push(`Upstream ${upstream}: ahead ${ahead}, behind ${behind}`);
      }
      if (files.length > 0) {
        summaryLines.push(`${files.length} file(s) opened.`);
      }
      if (carried.length > 0) {
        summaryLines.push(`${carried.length} carried conflict(s) — see 'sd conflicts'.`);
      }
      if (clean) {
        summaryLines.push("Working tree clean.");
      }
      rs.addRecord(
        [
          { tag: "kind", value: "branch" },
          { tag: "branch", value: branch },
          { tag: "stream", value: stream },
          { tag: "remoteBranch", value: binding?.remoteBranch ?? "" },
          { tag: "head", value: head.sha ?? "" },
          { tag: "upstream", value: upstream ?? "" },
          { tag: "ahead", value: ahead },
          { tag: "behind", value: behind },
          { tag: "clean", value: clean },
          { tag: "conflicts", value: carried.length },
        ],
        summaryLines.join("\n"),
      );

      for (const f of files) {
        const chunks = ownedChunksLabel(pending.chunkOwnership, ctx.repoRoot, f.depotPath, f.workspacePath, f.action, f.type, f.cl);
        const tags = [
          { tag: "kind", value: "file" },
          { tag: "cl", value: f.cl },
          { tag: "action", value: f.action },
          { tag: "path", value: f.path },
        ];
        if (chunks) {
          tags.push({ tag: "chunks", value: chunks });
        }
        rs.addRecord(
          tags,
          `  ${f.action}\t${f.path}\t(${f.cl})${chunks ? ` [chunks ${chunks}]` : ""}`,
        );
      }

      addConflictRecords(rs, carried, pending);

      return rs;
    });
  };
}

/**
 * Upstream tracking ref of the current branch in short form (e.g. `origin/main`
 * or a local tracking branch). Null when no upstream is configured.
 */
function detectUpstream(repoRoot: string): string | null {
  const r = git(["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"], { cwd: repoRoot });
  if (r.status !== 0) {
    return null;
  }
  const v = r.stdout.trim();
  return v || null;
}

/**
 * Commits HEAD is ahead of, and behind, its upstream. `git rev-list
 * --left-right --count <upstream>...HEAD` emits `<behind>\t<ahead>`.
 */
function aheadBehind(repoRoot: string, upstream: string): { ahead: number; behind: number } {
  const r = git(["rev-list", "--left-right", "--count", `${upstream}...HEAD`], { cwd: repoRoot });
  if (r.status !== 0) {
    return { ahead: 0, behind: 0 };
  }
  const [behindStr, aheadStr] = r.stdout.trim().split(/\s+/);
  return { ahead: parseInt(aheadStr, 10) || 0, behind: parseInt(behindStr, 10) || 0 };
}
