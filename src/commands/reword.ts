import { ResultSet } from "../domain/ResultSet.js";
import { runMutatingCommand } from "../runtime.js";
import { pal } from "../git/pal.js";
import { resolveCommit } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { mutatePending, mutateState, readPending } from "../workspace/pending.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import { DEFAULT_CL, DEFAULT_STREAM, type SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { ConfigResolver } from "../config/resolver.js";
import { updateRefCas } from "../git/refs.js";
import type { SdContext } from "../context.js";
import { isObjectOrNull, isRuntimeString } from "../domain/runtime-type.js";

interface RewordCommandOpts {
  change?: string;
  c?: string;
  description?: string;
  d?: string;
}

type NormalizeRewordArgsResultContract = { commitish?: string; cmdOpts: RewordCommandOpts };
function normalizeRewordArgs<TUnparsed, TUnparsed1>(arg1: TUnparsed, arg2: TUnparsed1): NormalizeRewordArgsResultContract {
  if (isRuntimeString(arg1)) {
    return { commitish: arg1, cmdOpts: isRewordCommandOpts(arg2) ? arg2 : {} };
  }
  if (isRewordCommandOpts(arg1)) {
    return { cmdOpts: arg1 };
  }
  if (isRewordCommandOpts(arg2)) {
    return { cmdOpts: arg2 };
  }
  return { cmdOpts: {} };
}

function isRewordCommandOpts<TUnparsed>(value: TUnparsed): value is TUnparsed & RewordCommandOpts {
  return Boolean(value) && isObjectOrNull(value) && !Array.isArray(value) && (
    Object.prototype.hasOwnProperty.call(value, "change") ||
    Object.prototype.hasOwnProperty.call(value, "c") ||
    Object.prototype.hasOwnProperty.call(value, "description") ||
    Object.prototype.hasOwnProperty.call(value, "d")
  );
}

export function registerReword(globals: SdGlobalOpts) {
  return async <TUnparsed, TUnparsed1>(arg1: TUnparsed, arg2: TUnparsed1) => {
    const { commitish, cmdOpts } = normalizeRewordArgs(arg1, arg2);
    return runMutatingCommand("reword", globals, "rewriting", async (ctx) => {
      const description = cmdOpts.description ?? cmdOpts.d;
      const change = cmdOpts.change ?? cmdOpts.c;
      if (change !== undefined) {
        return rewordPending(ctx, change, description);
      }
      if (commitish !== undefined) {
        return rewordCommit(ctx, commitish, description);
      }
      throw new SodaError({
        sdMessage: "soda: 'sd reword' requires either -c <cl> or a commit-ish positional.",
        hint: "Use 'sd reword -c <cl> -d <description>' to rename a pending changelist description, or 'sd reword <commit-ish> -d <description>' to rewrite the current HEAD commit.",
      });
    });
  };
}

async function rewordPending(ctx: SdContext, cl: string, description: string | undefined): Promise<ResultSet> {
  if (description === undefined) {
    throw new SodaError({
      sdMessage: "soda: rewording a pending changelist requires -d.",
      hint: "Run 'sd reword -c <cl> -d <description>'.",
    });
  }
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const target = pending.changelists[cl ?? DEFAULT_CL];
  if (!target) {
    throw new SodaError({ sdMessage: `Change ${cl} unknown.` });
  }
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const next = state.changelists[cl ?? DEFAULT_CL];
    if (!next) {
      throw new SodaError({ sdMessage: `Change ${cl} unknown.` });
    }
    next.description = description;
    next.updatedAt = new Date().toISOString();
  });
  const rs = new ResultSet("reword");
  rs.addRecord(
    [
      { tag: "cl", value: cl },
      { tag: "description", value: description },
    ],
    `Change ${cl} reworded.`,
  );
  return rs;
}

async function rewordCommit(ctx: SdContext, commitish: string, description: string | undefined): Promise<ResultSet> {
  if (description === undefined) {
    throw new SodaError({
      sdMessage: "soda: rewording a commit requires -d.",
      hint: "Run 'sd reword <commit-ish> -d <description>'.",
    });
  }

  const head = readHeadDirect(ctx.repoRoot);
  const resolved = resolveCommit(commitish, ctx.repoRoot);
  if (!resolved) {
    throw new SodaError({ sdMessage: `Commit ${commitish} unknown.` });
  }
  if (resolved !== head.sha) {
    throw new SodaError({
      sdMessage: "soda: reword only rewrites the current HEAD commit.",
      hint: "Resolve the commit-ish to HEAD before rewording it.",
    });
  }

  const remoteRefs = remoteTrackingRefsContaining(resolved, ctx.repoRoot);
  for (const remoteRef of remoteRefs) {
    throw new SodaError({
      sdMessage: `soda: cannot reword ${resolved}; it is already reachable from remote-tracking ref ${remoteRef}.`,
    });
  }

  const treeSha = pal.history.revParse(`${resolved}^{tree}`, ctx.repoRoot);
  if (!treeSha) {
    throw new Error(`unable to resolve tree for ${resolved}`);
  }

  const parentsLine = pal.commit.revListParents(resolved, ctx.repoRoot).stdout.trim();
  const parents = parentsLine === "" ? [] : parentsLine.split(/\s+/).slice(1);
  const authorInfo = pal.commit.logFormat(["--format=%an%n%ae%n%aI", "-1", resolved], ctx.repoRoot).stdout.trim();
  const [authorName, authorEmail, authorDate] = authorInfo.split("\n");

  const resolver = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
  const env = {
    GIT_AUTHOR_NAME: authorName,
    GIT_AUTHOR_EMAIL: authorEmail,
    GIT_AUTHOR_DATE: authorDate,
    GIT_COMMITTER_NAME: authorName,
    GIT_COMMITTER_EMAIL: authorEmail,
    GIT_COMMITTER_DATE: authorDate,
  };

  const commitResult = pal.commit.commitTree(resolver.gitConfigArgs(), treeSha, description, parents, {
    cwd: ctx.repoRoot,
    env,
  });
  if (commitResult.status !== 0) {
    throw new Error(`commit-tree: ${commitResult.stderr}`);
  }

  const newSha = commitResult.stdout.trim();

  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === undefined) {
    streams = await mutateStreams(ctx.workspaceDir, (state) => {
      if (state.current[ctx.wtName] === undefined) {
        state.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  const stream = currentStream(streams, ctx.wtName);
  const onStream = stream !== DEFAULT_STREAM;

  if (!head.ref && !onStream) {
    throw new SodaError({
      sdMessage: "soda: cannot reword on detached HEAD.",
      hint: "Check out a branch with 'git switch <branch>' first, or 'sd stream switch <name>'.",
    });
  }

  const targetRef = onStream ? `refs/sd/streams/${stream}` : head.ref!;
  const targetLabel = onStream ? `stream ${stream}` : targetRef.replace(/^refs\/heads\//, "");
  const curHeadOnRef = pal.history.revParse(targetRef, ctx.repoRoot);
  if (curHeadOnRef !== head.sha) {
    throw new SodaError({
      sdMessage: `soda: ${targetLabel} moved during reword (now ${curHeadOnRef}; was ${head.sha}). Sync and try again.`,
    });
  }
  updateRefCas(targetRef, newSha, head.sha, ctx.repoRoot);

  if (onStream) {
    const mv = pal.refs.updateRefNoDeref("HEAD", newSha, ctx.repoRoot);
    if (mv.status !== 0) {
      throw new Error(`failed to advance detached HEAD: ${mv.stderr}`);
    }
  }

  await mutateState(ctx.workspaceDir, ctx.wtName, (state) => {
    state.lastKnownHEAD = newSha;
    state.lastReconcileAt = new Date().toISOString();
  });

  if (onStream) {
    await mutateStreams(ctx.workspaceDir, (state) => {
      if (state.streams[stream]) {
        state.streams[stream].tip = newSha;
      }
    });
  }

  const rs = new ResultSet("reword");
  rs.addRecord(
    [
      { tag: "commit", value: newSha },
      { tag: "description", value: description },
    ],
    `Rewrote ${resolved} as ${newSha}.`,
  );
  return rs;
}

function remoteTrackingRefsContaining(sha: string, cwd: string): string[] {
  const result = pal.refs.remoteBranchesContaining(sha, cwd);
  if (result.status !== 0) {
    throw new Error(`checking remote tracking refs failed: ${result.stderr}`);
  }
  return result.stdout
    .split(/\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}
