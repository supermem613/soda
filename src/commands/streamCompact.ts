import { StructuredResult } from "../domain/StructuredResult.js";
import { runMutatingCommand } from "../runtime.js";
import { pal } from "../git/pal.js";
import { resolveCommit } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { mutateState, readPending } from "../workspace/pending.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import { DEFAULT_STREAM, type SdGlobalOpts, type Stream } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { ConfigResolver } from "../config/resolver.js";
import { updateRefCas } from "../git/refs.js";
import type { SdContext } from "../context.js";
import { profileDir } from "../config/paths.js";
import path from "node:path";
import { fs } from "../platform/hostFs.js";

/** GitHub hard blob limit. Report objects at or above this as blocking. Measurement: GH001 100.00 MB. */
export const STREAM_COMPACT_HARD_BLOB_BYTES = 100 * 1024 * 1024;
/** GitHub recommended maximum. Measurement: GH recommended maximum file size warnings at 50 MB. */
export const STREAM_COMPACT_WARN_BLOB_BYTES = 50 * 1024 * 1024;

export interface StreamCompactOpts {
  n?: boolean;
  reason?: string;
  base?: string;
  /** Optional size threshold override for oversized scan (bytes). */
  threshold?: number;
}

export interface OversizedObject {
  oid: string;
  path: string;
  bytes: number;
  severity: "warn" | "block";
}

export interface StreamCompactResult {
  op: "stream-compact";
  dryRun: boolean;
  stream: string;
  base: string;
  oldTip: string;
  newTip: string | null;
  droppedCommits: number;
  tree: string;
  reason: string | null;
  recoveryRef: string | null;
  recoveryPath: string | null;
  oversizedObjects: OversizedObject[];
  remediation: string;
}

/**
 * Collapse the unpushed ahead-range of the current stream onto a verified base
 * tip while keeping the current tip tree. One new commit replaces N local
 * commits. Opt-in recovery only; not automatic.
 */
export function registerStreamCompact(globals: SdGlobalOpts) {
  return async (cmdOpts: StreamCompactOpts) => {
    // CLI is `sd stream compact`. Journal command stays `stream` so capture and
    // schema stay on the stream verb; undo treats argv compact as non-undoable.
    return runMutatingCommand("stream", globals, "compacting stream history", async (ctx) => {
      const result = await compactCurrentStream(ctx, cmdOpts);
      return new StructuredResult("stream", result);
    });
  };
}

export async function compactCurrentStream(ctx: SdContext, cmdOpts: StreamCompactOpts): Promise<StreamCompactResult> {
  const dryRun = !!cmdOpts.n;
  const reason = (cmdOpts.reason ?? "").trim();
  if (!dryRun && reason.length === 0) {
    throw new SodaError({
      sdMessage: "soda: stream compact requires --reason <text> (or pass -n to preview).",
      hint: "Example: sd stream compact --reason \"drop oversized POR intermediate blobs\".",
    });
  }

  const head = readHeadDirect(ctx.repoRoot);
  if (!head.sha) {
    throw new SodaError({ sdMessage: "soda: cannot compact on an unborn HEAD." });
  }

  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const openedTotal = Object.values(pending.changelists).reduce((n, ch) => n + ch.files.length, 0);
  if (openedTotal > 0) {
    throw new SodaError({
      sdMessage: `soda: ${openedTotal} opened file(s) block stream compact.`,
      hint: "Submit, revert, or shelf opened files first.",
    });
  }

  const dirty = pal.index.statusPorcelain(ctx.repoRoot);
  if (dirty.status !== 0) {
    throw new SodaError({ sdMessage: `soda: cannot read worktree status: ${dirty.stderr.trim()}` });
  }
  if (dirty.stdout.trim().length > 0) {
    throw new SodaError({
      sdMessage: "soda: dirty worktree blocks stream compact.",
      hint: "Submit, revert, or clean the worktree first.",
    });
  }

  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === undefined) {
    streams = await mutateStreams(ctx.workspaceDir, (state) => {
      if (state.current[ctx.wtName] === undefined) {
        state.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  const streamName = currentStream(streams, ctx.wtName);
  const binding = streams.streams[streamName];
  const onStream = streamName !== DEFAULT_STREAM;

  if (!head.ref && !onStream) {
    throw new SodaError({
      sdMessage: "soda: cannot compact on detached HEAD outside a named stream.",
      hint: "Check out a branch or switch to a stream first.",
    });
  }

  const baseSha = resolveCompactBase(ctx, cmdOpts.base, streamName, binding, head);
  if (!pal.history.isAncestor(baseSha, head.sha, ctx.repoRoot)) {
    throw new SodaError({
      sdMessage: `soda: base ${baseSha} is not an ancestor of HEAD ${head.sha}.`,
      hint: "Pass --base <rev> that is already in this stream's history, or pull first.",
    });
  }

  if (baseSha === head.sha) {
    throw new SodaError({
      sdMessage: "soda: nothing to compact; HEAD already equals the base tip.",
      hint: "Stream compact collapses commits in base..HEAD only.",
    });
  }

  const droppedCommits = pal.history.revListCount(baseSha, head.sha, ctx.repoRoot);
  if (droppedCommits <= 0) {
    throw new SodaError({
      sdMessage: "soda: nothing to compact; no commits in base..HEAD.",
    });
  }

  const treeSha = pal.history.revParse(`${head.sha}^{tree}`, ctx.repoRoot);
  if (!treeSha) {
    throw new Error(`unable to resolve tree for ${head.sha}`);
  }

  const warnThreshold = cmdOpts.threshold ?? STREAM_COMPACT_WARN_BLOB_BYTES;
  const oversizedObjects = listOversizedObjectsInRange(baseSha, head.sha, ctx.repoRoot, warnThreshold);
  const remediation =
    oversizedObjects.some((o) => o.severity === "block")
      ? "sd stream compact --reason \"…\" collapses base..HEAD onto one tip-tree commit so intermediate oversized blobs leave the publish range."
      : oversizedObjects.length > 0
        ? "Preview found large blobs in the ahead range. Run without -n after review."
        : "No oversized blobs at the scan threshold in base..HEAD.";

  const targetRef = onStream ? `refs/sd/streams/${streamName}` : head.ref!;
  const targetLabel = onStream ? `stream ${streamName}` : targetRef.replace(/^refs\/heads\//, "");

  if (dryRun) {
    return {
      op: "stream-compact",
      dryRun: true,
      stream: streamName,
      base: baseSha,
      oldTip: head.sha,
      newTip: null,
      droppedCommits,
      tree: treeSha,
      reason: reason.length > 0 ? reason : null,
      recoveryRef: null,
      recoveryPath: null,
      oversizedObjects,
      remediation,
    };
  }

  const stamp = new Date().toISOString().replace(/[:.]/g, "-");
  const recoveryRef = `refs/sd/recovery/stream-compact/${stamp}`;
  const mkRecovery = pal.refs.updateRef(recoveryRef, head.sha, ctx.repoRoot);
  if (mkRecovery.status !== 0) {
    throw new SodaError({ sdMessage: `soda: failed to write recovery ref: ${mkRecovery.stderr.trim()}` });
  }

  const recoveryPath = writeRecoverySidecar(ctx, {
    stamp,
    stream: streamName,
    base: baseSha,
    oldTip: head.sha,
    tree: treeSha,
    reason,
    recoveryRef,
    droppedCommits,
  });

  const message = [
    `sd stream compact: ${reason}`,
    "",
    `Collapsed ${droppedCommits} commit(s) onto ${baseSha.slice(0, 12)}.`,
    `Previous tip preserved at ${recoveryRef}.`,
  ].join("\n");

  const resolver = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
  const commitResult = pal.commit.commitTree(resolver.gitConfigArgs(), treeSha, message, [baseSha], {
    cwd: ctx.repoRoot,
  });
  if (commitResult.status !== 0) {
    throw new Error(`commit-tree: ${commitResult.stderr}`);
  }
  const newSha = commitResult.stdout.trim();

  const curOnRef = pal.history.revParse(targetRef, ctx.repoRoot);
  if (curOnRef !== head.sha) {
    throw new SodaError({
      sdMessage: `soda: ${targetLabel} moved during compact (now ${curOnRef}; was ${head.sha}). Sync and try again.`,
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
      if (state.streams[streamName]) {
        state.streams[streamName].tip = newSha;
      }
    });
  }

  // Keep lastPushedTip unchanged. When it still equals the remote tip, push uses
  // force-with-lease after this local rewrite. When the range was never published,
  // the new tip remains a fast-forward of the base and push stays FF-only.

  return {
    op: "stream-compact",
    dryRun: false,
    stream: streamName,
    base: baseSha,
    oldTip: head.sha,
    newTip: newSha,
    droppedCommits,
    tree: treeSha,
    reason,
    recoveryRef,
    recoveryPath,
    oversizedObjects,
    remediation,
  };
}

function resolveCompactBase(
  ctx: SdContext,
  explicitBase: string | undefined,
  streamName: string,
  binding: Stream | undefined,
  head: { sha: string | null; ref: string | null },
): string {
  if (explicitBase) {
    const resolved = resolveCommit(explicitBase, ctx.repoRoot);
    if (!resolved) {
      throw new SodaError({ sdMessage: `soda: unknown --base revision ${explicitBase}.` });
    }
    return resolved;
  }

  if (binding?.lastPushedTip) {
    const tip = resolveCommit(binding.lastPushedTip, ctx.repoRoot);
    if (tip) {
      return tip;
    }
  }

  if (streamName !== DEFAULT_STREAM && binding?.remoteBranch) {
    const remote = binding.remote ?? "origin";
    const tracking = `${remote}/${binding.remoteBranch}`;
    const remoteTip = pal.history.revParse(tracking, ctx.repoRoot);
    if (remoteTip) {
      return remoteTip;
    }
  }

  if (streamName === DEFAULT_STREAM && head.ref) {
    const upstream = pal.history.revParse(`${head.ref}@{upstream}`, ctx.repoRoot);
    if (upstream) {
      return upstream;
    }
    const branch = head.ref.replace(/^refs\/heads\//, "");
    const originMain = pal.history.revParse(`origin/${branch}`, ctx.repoRoot);
    if (originMain) {
      return originMain;
    }
  }

  throw new SodaError({
    sdMessage: "soda: stream compact needs a base tip (upstream, lastPushedTip, or --base).",
    hint: "Pass --base <rev> for the verified tip to collapse onto, usually origin/main.",
  });
}

function writeRecoverySidecar(
  ctx: SdContext,
  payload: {
    stamp: string;
    stream: string;
    base: string;
    oldTip: string;
    tree: string;
    reason: string;
    recoveryRef: string;
    droppedCommits: number;
  },
): string {
  const dir = path.join(profileDir(ctx.homeDir), "stream-compact-recovery");
  fs.mkdirSync(dir, { recursive: true });
  const safeStream = payload.stream.replace(/[^\w.-]+/g, "_");
  const filePath = path.join(dir, `stream-compact-${safeStream}-${payload.stamp}.json`);
  fs.writeFileSync(filePath, JSON.stringify({ ...payload, writtenAt: new Date().toISOString() }, null, 2) + "\n", "utf8");
  return filePath;
}

/**
 * List blob objects reachable from head but not from base that meet the size
 * threshold. Paths come from rev-list --objects when present.
 */
export function listOversizedObjectsInRange(
  base: string,
  head: string,
  cwd: string,
  warnThresholdBytes: number,
): OversizedObject[] {
  const listed = pal.history.revListObjects(`${base}..${head}`, cwd);
  if (listed.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: failed to list objects in ${base.slice(0, 12)}..${head.slice(0, 12)}: ${listed.stderr.trim()}`,
    });
  }

  const oidToPath = new Map<string, string>();
  for (const line of listed.stdout.split(/\r?\n/)) {
    if (!line) {
      continue;
    }
    const sp = line.indexOf(" ");
    if (sp === -1) {
      oidToPath.set(line.trim(), "");
    } else {
      oidToPath.set(line.slice(0, sp).trim(), line.slice(sp + 1).trim());
    }
  }
  if (oidToPath.size === 0) {
    return [];
  }

  const oids = [...oidToPath.keys()];
  const sizes = pal.history.objectSizes(oids, cwd);
  const out: OversizedObject[] = [];
  for (const [oid, size] of sizes) {
    if (size < warnThresholdBytes) {
      continue;
    }
    out.push({
      oid,
      path: oidToPath.get(oid) ?? "",
      bytes: size,
      severity: size >= STREAM_COMPACT_HARD_BLOB_BYTES ? "block" : "warn",
    });
  }
  out.sort((a, b) => b.bytes - a.bytes || a.path.localeCompare(b.path));
  return out;
}
