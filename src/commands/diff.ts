import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, resolveFileArg, runReadCommand, toDepotPath } from "../runtime.js";
import { fileNotOpened, SodaError } from "../errors.js";
import { fileVisibleForChangelist, findOpenedFile, readPending, readPendingStaleOpenedDiagnostics, type PendingStaleOpenedDiagnostic } from "../workspace/pending.js";
import { pal } from "../git/pal.js";
import { readHeadBlob, readHeadWorktreeForm } from "../chunks/reconstruct.js";
import { worktreeForm } from "../git/materialize.js";
import { catBlobsBatch, filterAffectedPaths, readBlobsAtBatch } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";
import { assertPathNotStaged, stagedIndexPaths } from "./stagedIndex.js";
import { checkpointChunkViews, projectCheckpointOwnership } from "../chunks/ownership.js";
import { readOwnershipResolution } from "../chunks/store.js";
import { DEFAULT_CL, DEFAULT_STREAM, type PendingChangelist, type PendingState, type SdGlobalOpts } from "../domain/types.js";
import {
  renderClDiffTargets,
  type ClDiffTarget,
  type RenderClDiffOptions,
  type RenderedClDiff,
} from "../output/clDiff.js";
import { enumerateCommittedHistoryItems, enumerateCommittedHistoryManifestItems } from "../diff/historyTarget.js";
import { buildDpkDiffResultSet } from "../diff/dpkTransform.js";
import { resolveStreamPreviewTarget } from "../diff/streamTarget.js";
import { formatErrorJson, formatResult } from "../formatters/index.js";
import { productionHost } from "../platform/host.js";
import type { PerfRecorder } from "../platform/perf.js";
import { currentStream, readStreams, mutateStreams } from "../workspace/streams.js";
import { readGlobalSidequests } from "../workspace/globalSidequests.js";
import { emitAutoDiscoveryWarnings, previewAutoDiscoveredPending } from "../reconcile/autoDiscovery.js";
import type { SdContext } from "../context.js";
import { expandPathArgs, type OpenedRef } from "./pathargs.js";
import { invocationWorkingDir } from "./pathPolicy.js";
import type { JsonObject } from "../domain/json.js";

/**
 * sd diff [file...] — show diff between have-rev and workspace.
 *
 * Only operates on opened files. With no args, diffs all opened files
 * in any CL. Underlying engine: `git diff --no-index` against a tempfile
 * holding the have-rev blob.
 */
export function registerDiff(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { c?: string; stream?: string; fromDpk?: string; from?: string; to?: string }) => {
    // A .dpk pack is a portable, read-only artifact. It is served before the
    // repo-bound runner so `sd diff -p <pack>` works from any directory
    // without an initialized soda repo, mirroring vdiff's captured-bundle path.
    if (cmdOpts.fromDpk) {
      const io = globals.host ?? productionHost;
      try {
        if (cmdOpts.c || cmdOpts.stream || cmdOpts.from !== undefined || cmdOpts.to !== undefined) {
          throw new SodaError({ sdMessage: "soda: -p cannot be combined with other diff source selectors." });
        }
        const rs = await buildDpkDiffResultSet(invocationWorkingDir(globals), cmdOpts.fromDpk, true);
        io.out(formatResult(rs));
      } catch (err) {
        if (err instanceof SodaError) {
          io.out(formatErrorJson("diff", err));
          io.exit(err.exitCode);
        }
        throw err;
      }
      return;
    }
    return runReadCommand("diff", globals, async (ctx) => {
      if (cmdOpts.stream && cmdOpts.c) {
        throw new SodaError({ sdMessage: "soda: stream and commit source selectors cannot be combined." });
      }
      if (cmdOpts.from === undefined && cmdOpts.to !== undefined) {
        throw new SodaError({ sdMessage: "soda: -t requires -i." });
      }
      if (cmdOpts.from !== undefined && (cmdOpts.c || cmdOpts.stream)) {
        throw new SodaError({ sdMessage: "soda: -i cannot be combined with other diff source selectors." });
      }
      const preview = previewAutoDiscoveredPending(readPending(ctx.workspaceDir, ctx.wtName), ctx.repoRoot);
      emitAutoDiscoveryWarnings(preview.warnings);
      // JSON-only: the structured bundle (meta + file + chunk records) is the
      // sole diff output. The old lean --text patch path is gone.
      return buildDiffResultSet(
        ctx,
        files,
        cmdOpts,
        true,
        { inProcessFullContext: cmdOpts.stream !== undefined },
        preview.pending,
      );
    });
  };
}

export type StreamPreviewRecord = JsonObject;

export async function buildStreamPreviewManifestRecords(
  ctx: SdContext,
  streamName: string,
  perf?: PerfRecorder,
): Promise<StreamPreviewRecord[]> {
  const streamPreview = await buildStreamPreviewDiffTargets(ctx, streamName, perf, { manifestOnly: true });
  const head = streamPreview.head ?? readHeadDirect(ctx.repoRoot).sha ?? "";
  return [
    { kind: "meta", head, previewKind: "stream", previewStream: streamPreview.streamName, readOnly: true },
    ...streamPreview.diffTargets.map((target) => ({
      kind: "file",
      path: depotToRepoRel(target.depotPath),
      action: target.action,
      cl: target.change,
      type: target.type,
      readOnly: true,
    })),
  ];
}

export async function buildStreamPreviewFileRecords(
  ctx: SdContext,
  streamName: string,
  filePath: string,
  perf?: PerfRecorder,
): Promise<StreamPreviewRecord> {
  const streamPreview = await buildStreamPreviewDiffTargets(ctx, streamName, perf);
  const target = streamPreview.diffTargets.find((candidate) => depotToRepoRel(candidate.depotPath) === filePath);
  if (!target) {
    throw fileNotOpened(filePath);
  }
  const [rendered] = renderClDiffTargets(
    [{ ...target, readOnly: true }],
    ctx.repoRoot,
    { fullText: true, inProcessFullContext: true, perf },
  );
  return renderedClDiffToRecord(rendered, true);
}

async function buildFromRangeDiffResultSet(
  ctx: SdContext,
  files: string[],
  from: string,
  to: string | undefined,
  bundle: boolean,
  opts: RenderClDiffOptions,
): Promise<ResultSet> {
  const rs = new ResultSet("diff");
  const fromSha = pal.history.revParse(from, ctx.repoRoot);
  if (!fromSha) {
    throw new SodaError({ sdMessage: `soda: -i revision ${from} is unknown.` });
  }
  const toRef = to ?? "HEAD";
  const toSha = pal.history.revParse(toRef, ctx.repoRoot);
  if (!toSha) {
    throw new SodaError({ sdMessage: `soda: -t revision ${toRef} is unknown.` });
  }
  const diffTargets = await buildRevRangeDiffTargets(ctx, fromSha, toSha);
  const selected = selectRangeTargetsByPathspec(diffTargets, files, ctx);
  if (bundle) {
    const renderedTargets = renderClDiffTargets(
      selected.map((target) => ({ ...target, readOnly: true })),
      ctx.repoRoot,
      opts,
    );
    rs.addRecord(
      [
        { tag: "kind", value: "meta" },
        { tag: "head", value: toSha },
        { tag: "from", value: fromSha },
        { tag: "to", value: toSha },
        { tag: "previewKind", value: "revrange" },
        { tag: "readOnly", value: true },
        { tag: "bundleStore", value: asResultValue(renderedTargets[0]?.bundleStore ?? { entries: {} }) },
      ],
      `range ${fromSha}..${toSha}`,
    );
    for (const rendered of renderedTargets) {
      const recordFields = recordToResultFields(renderedClDiffToRecord(rendered, bundle));
      rs.addRecord(recordFields, rendered.display);
    }
    return rs;
  }
  const readOnlyTargets = selected.map((target) => ({ ...target, readOnly: true }));
  for (const rendered of renderClDiffTargets(readOnlyTargets, ctx.repoRoot, opts)) {
    const recordFields = recordToResultFields(renderedClDiffToRecord(rendered, bundle));
    rs.addRecord(recordFields, rendered.display);
  }
  return rs;
}

async function buildStreamPreviewDiffResultSet(
  ctx: SdContext,
  stream: string,
  bundle: boolean,
  opts: RenderClDiffOptions,
): Promise<ResultSet> {
  const rs = new ResultSet("diff");
  const finishStreamPreview = opts.perf ? startPerfMilestone(opts.perf, "vdiff:stream-preview") : undefined;
  try {
    const streamPreview = await buildStreamPreviewDiffTargets(ctx, stream, opts.perf);
    if (bundle) {
      const head = streamPreview.head ?? readHeadDirect(ctx.repoRoot).sha ?? "";
      rs.addRecord(
        [
          { tag: "kind", value: "meta" },
          { tag: "head", value: head },
          { tag: "previewKind", value: "stream" },
          { tag: "previewStream", value: streamPreview.streamName },
          { tag: "readOnly", value: true },
        ],
        `head ${head}`,
      );
    }
    const finishRenderTargets = opts.perf ? startPerfMilestone(opts.perf, "vdiff:stream-preview:render-targets") : undefined;
    try {
      const readOnlyTargets = streamPreview.diffTargets.map((target) => ({ ...target, readOnly: true }));
      for (const rendered of renderClDiffTargets(readOnlyTargets, ctx.repoRoot, opts)) {
        const recordFields = recordToResultFields(renderedClDiffToRecord(rendered, bundle));
        rs.addRecord(recordFields, rendered.display);
      }
      return rs;
    } finally {
      finishRenderTargets?.();
    }
  } finally {
    finishStreamPreview?.();
  }
}

export async function buildDiffResultSet(
  ctx: SdContext,
  files: string[],
  cmdOpts: { c?: string; stream?: string; from?: string; to?: string },
  bundle: boolean,
  opts: RenderClDiffOptions = {},
  pendingOverride?: PendingState,
): Promise<ResultSet> {
  const pending = pendingOverride ?? readPending(ctx.workspaceDir, ctx.wtName);
  const rs = new ResultSet("diff");

  const targets: { abs: string; depot: string; haveRev: string; action: string; type: string; change?: string; header?: string; ownsCurrentChunks: boolean }[] = [];
  const staleDiagnostics = !cmdOpts.stream ? readPendingStaleOpenedDiagnostics(pending, ctx.repoRoot) : [];
  const staleDiagnosticsByKey = new Map(staleDiagnostics.map((diagnostic) => [`${diagnostic.cl}:${diagnostic.depotPath}`, diagnostic]));
  const emittedDiagnostics = new Set<string>();
  const emitStaleDiagnostic = (diagnostic: PendingStaleOpenedDiagnostic) => {
    const key = `${diagnostic.cl}:${diagnostic.depotPath}`;
    if (emittedDiagnostics.has(key)) {
      return;
    }
    emittedDiagnostics.add(key);
    rs.addRecord(
      [
        { tag: "kind", value: "diagnostic" },
        { tag: "diagnosticKind", value: diagnostic.kind },
        { tag: "cl", value: diagnostic.cl },
        { tag: "path", value: diagnostic.path },
        { tag: "issue", value: diagnostic.issue },
        { tag: "repairHint", value: diagnostic.repairHint },
        { tag: "haveRev", value: diagnostic.haveRev ?? "" },
      ],
      `${diagnostic.path} (${diagnostic.issue})`,
    );
  };

  if (cmdOpts.from !== undefined) {
    return buildFromRangeDiffResultSet(ctx, files, cmdOpts.from, cmdOpts.to, bundle, opts);
  }

  if (cmdOpts.stream) {
    return buildStreamPreviewDiffResultSet(ctx, cmdOpts.stream, bundle, opts);
  }

  if (cmdOpts.c) {
    const ch = pending.changelists[cmdOpts.c];
    if (!ch) {
      // Not a pending CL: resolve as a git commit and show it. The
      // displayed change id is the full sha so output never carries a
      // short, ambiguity-prone form.
      const submittedSha = pal.history.resolveCommit(cmdOpts.c, ctx.repoRoot);
      if (!submittedSha) {
        throw new SodaError({ sdMessage: `Change ${cmdOpts.c} unknown.` });
      }
      const diffTargets = await buildCommittedDiffTargets(ctx, submittedSha);
      if (bundle) {
        const head = readHeadDirect(ctx.repoRoot);
        rs.addRecord(
          [{ tag: "kind", value: "meta" }, { tag: "head", value: head.sha ?? "" }],
          `head ${head.sha ?? ""}`,
        );
      }
      for (const rendered of renderClDiffTargets(diffTargets, ctx.repoRoot, opts)) {
        rendered.readOnly = true;
        const recordFields = [
          ...(bundle ? [{ tag: "kind", value: "file" }] : []),
          { tag: "path", value: depotToRepoRel(rendered.depotPath) },
          { tag: "action", value: rendered.action },
          ...(rendered.change ? [{ tag: "cl", value: rendered.change }] : []),
          { tag: "oldPath", value: depotToRepoRel(rendered.oldPath) },
          { tag: "newPath", value: depotToRepoRel(rendered.newPath) },
          { tag: "format", value: rendered.format },
          { tag: "additions", value: rendered.additions },
          { tag: "deletions", value: rendered.deletions },
          { tag: "diff", value: rendered.diff },
          ...(rendered.type ? [{ tag: "type", value: rendered.type }] : []),
          ...(rendered.ocd !== undefined ? [{ tag: "ocd", value: rendered.ocd }] : []),
          ...(rendered.depotSpec ? [{ tag: "depotSpec", value: rendered.depotSpec }] : []),
          ...(rendered.baseRev !== undefined ? [{ tag: "baseRev", value: asResultValue(rendered.baseRev) }] : []),
          ...(rendered.mappedSpec ? [{ tag: "mappedSpec", value: asResultValue(rendered.mappedSpec) }] : []),
          ...(rendered.orig ? [{ tag: "orig", value: asResultValue(rendered.orig) }] : []),
          ...(rendered.changed ? [{ tag: "changed", value: asResultValue(rendered.changed) }] : []),
          ...(rendered.oldContent !== undefined ? [{ tag: "oldContent", value: asResultValue(rendered.oldContent) }] : []),
          ...(rendered.newContent !== undefined ? [{ tag: "newContent", value: asResultValue(rendered.newContent) }] : []),
          ...(rendered.source ? [{ tag: "source", value: asResultValue(rendered.source) }] : []),
          ...(rendered.readOnly !== undefined ? [{ tag: "readOnly", value: rendered.readOnly }] : []),
          ...(rendered.context ? [{ tag: "context", value: asResultValue(rendered.context) }] : []),
        ];
        rs.addRecord(recordFields, rendered.display);
      }
      return rs;
    }
    const openedRefs: OpenedRef[] = ch.files.map((file) => ({ rel: depotToRepoRel(file.depotPath), abs: file.workspacePath }));
    const { expanded, unmatched } = expandPathArgs(files, openedRefs, invocationWorkingDir(ctx.globals));
    if (unmatched.length > 0) {
      throw new SodaError({ sdMessage: `soda: no opened files match ${unmatched.join(", ")}` });
    }
    const requestedFiles =
      files.length > 0
        ? expanded
          .map((fileArg) => {
            const abs = resolveFileArg(fileArg, ctx);
            const found = findOpenedFile(pending, abs);
            if (!found) {
              throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
            }
            const matchedFile = ch.files.find((candidate) => candidate.depotPath === found.file.depotPath);
            return matchedFile ? { abs, file: matchedFile } : null;
          })
          .filter((entry): entry is { abs: string; file: (typeof ch.files)[number] } => entry !== null)
        : ch.files.map((file) => ({ abs: file.workspacePath, file }));
    for (const [index, entry] of requestedFiles.entries()) {
      const stale = staleDiagnosticsByKey.get(`${cmdOpts.c}:${entry.file.depotPath}`);
      if (stale) {
        emitStaleDiagnostic(stale);
        continue;
      }
      targets.push({
        abs: entry.abs,
        depot: entry.file.depotPath,
        haveRev: entry.file.haveRev,
        action: entry.file.action,
        type: entry.file.type,
        change: cmdOpts.c,
        header: index === 0 ? changeHeader(cmdOpts.c, ch) : undefined,
        ownsCurrentChunks: fileVisibleForChangelist(pending, ctx.repoRoot, cmdOpts.c, entry.file),
      });
    }
  } else if (files.length === 0) {
    for (const [cl, ch] of orderedChangelists(pending.changelists)) {
      for (const [index, f] of ch.files.entries()) {
        const stale = staleDiagnosticsByKey.get(`${cl}:${f.depotPath}`);
        if (stale) {
          emitStaleDiagnostic(stale);
          continue;
        }
        targets.push({
          abs: f.workspacePath,
          depot: f.depotPath,
          haveRev: f.haveRev,
          action: f.action,
          type: f.type,
          change: cl,
          header: index === 0 ? changeHeader(cl, ch) : undefined,
          ownsCurrentChunks: fileVisibleForChangelist(pending, ctx.repoRoot, cl, f),
        });
      }
    }
  } else {
    const openedRefs: OpenedRef[] = [];
    for (const ch of Object.values(pending.changelists)) {
      for (const opened of ch.files) {
        openedRefs.push({ rel: depotToRepoRel(opened.depotPath), abs: opened.workspacePath });
      }
    }
    const { expanded, unmatched } = expandPathArgs(files, openedRefs, invocationWorkingDir(ctx.globals));
    if (unmatched.length > 0) {
      throw new SodaError({ sdMessage: `soda: no opened files match ${unmatched.join(", ")}` });
    }
    for (const f of expanded) {
      const abs = resolveFileArg(f, ctx);
      const found = findOpenedFile(pending, abs);
      if (!found) {
        throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
      }
      const stale = staleDiagnosticsByKey.get(`${found.cl}:${found.file.depotPath}`);
      if (stale) {
        emitStaleDiagnostic(stale);
        continue;
      }
      targets.push({
        abs,
        depot: found.file.depotPath,
        haveRev: found.file.haveRev,
        action: found.file.action,
        type: found.file.type,
        ownsCurrentChunks: true,
      });
    }
  }

  // One staged probe and two batched blob reads replace three git spawns per
  // target. The staged guard re-ran a whole-repo `diff --cached --name-only`
  // for every path, and each target separately read its base blob and its HEAD
  // blob, so a wide changelist paid one subprocess per path per read. submit
  // already hoists the staged set, and the batched readers are the same
  // primitives submit and the tree-level merge engine use.
  //
  // The batched readers return stored blob bytes, and every value below is
  // compared against or rendered beside working-tree bytes. Those agree only
  // where no filter applies, so one `check-attr` probe names the paths that need
  // the smudge and those alone fall back to the per-path filtered read. The
  // probe is a single spawn regardless of changelist width, so the batched shape
  // survives on a repo with no eol conversion, LFS or attribute-driven filter.
  const stagedPaths = targets.length > 0 ? stagedIndexPaths(ctx.repoRoot) : new Set<string>();
  const targetRels = [...new Set(targets.map((t) => repoRelPath(ctx, t)))];
  const filtered = filterAffectedPaths(ctx.repoRoot, targetRels);
  const headBlobs = await readBlobsAtBatch("HEAD", targetRels, ctx.repoRoot);
  const baseBlobs = await catBlobsBatch(
    [...new Set(targets.map((t) => t.haveRev).filter((rev) => isBlobId(rev)))],
    ctx.repoRoot,
  );
  // A path containing a newline cannot be addressed through the batched
  // ls-tree read, so it keeps the single read that always served it.
  const headBlobFor = (rel: string): Buffer | null => {
    if (filtered.has(rel)) {
      return readHeadWorktreeForm(ctx.repoRoot, rel);
    }
    return rel.includes("\n") || rel.includes("\r") ? readHeadBlob(ctx.repoRoot, rel) : headBlobs.get(rel) ?? null;
  };

  const diffTargets = targets.map((t): ClDiffTarget => {
    assertPathNotStaged(t.depot, repoRelPath(ctx, t), stagedPaths);
    const baseBlob = baseBlobForTarget(ctx, t, baseBlobs, headBlobFor, filtered);
    const dt: ClDiffTarget = {
      depotPath: t.depot,
      workspacePath: t.abs,
      action: t.action,
      type: t.type,
      haveRev: t.haveRev,
      change: t.change,
      header: t.header,
      baseBlob,
      targetWorkspacePath: t.action === "delete" ? undefined : t.abs,
    };
    if (!t.ownsCurrentChunks) {
      dt.targetBlob = baseBlob;
      dt.targetWorkspacePath = undefined;
    } else if (t.change && t.action === "edit") {
      // Chunk-scoped diff: when a changelist is named and the file is split
      // across changelists, diff against that CL's reconstructed blob so the
      // output shows only its chunks, not sibling chunks.
      if (pending.ownership?.[t.depot] !== undefined && fs.existsSync(t.abs)) {
        dt.targetBlob = projectCheckpointOwnership(readOwnershipResolution(ctx.repoRoot, t.depot), t.change, "include");
        dt.targetWorkspacePath = undefined;
      }
    }
    return dt;
  });

  const renderedTargets = renderClDiffTargets(diffTargets, ctx.repoRoot, opts);
  const renderedDiffTargets = diffTargets.map(
    (target, index) => renderedTargets[index] ?? fallbackRenderedTarget(target),
  );

  // Offline bundle: prepend a base anchor so a viewer with no checkout or
  // workspace still knows the HEAD the diff is against.
  if (bundle) {
    const head = readHeadDirect(ctx.repoRoot);
    rs.addRecord(
      [{ tag: "kind", value: "meta" }, { tag: "head", value: head.sha ?? "" }],
      `head ${head.sha ?? ""}`,
    );
  }

  for (const rendered of renderedDiffTargets) {
    const recordFields = [
      ...(bundle ? [{ tag: "kind", value: "file" }] : []),
      { tag: "path", value: depotToRepoRel(rendered.depotPath) },
      { tag: "action", value: rendered.action },
      ...(rendered.change ? [{ tag: "cl", value: rendered.change }] : []),
      { tag: "oldPath", value: depotToRepoRel(rendered.oldPath) },
      { tag: "newPath", value: depotToRepoRel(rendered.newPath) },
      { tag: "format", value: rendered.format },
      { tag: "additions", value: rendered.additions },
      { tag: "deletions", value: rendered.deletions },
      { tag: "diff", value: rendered.diff },
      ...(rendered.type ? [{ tag: "type", value: rendered.type }] : []),
      ...(rendered.ocd !== undefined ? [{ tag: "ocd", value: rendered.ocd }] : []),
      ...(rendered.depotSpec ? [{ tag: "depotSpec", value: rendered.depotSpec }] : []),
      ...(rendered.baseRev !== undefined ? [{ tag: "baseRev", value: asResultValue(rendered.baseRev) }] : []),
      ...(rendered.mappedSpec ? [{ tag: "mappedSpec", value: asResultValue(rendered.mappedSpec) }] : []),
      ...(rendered.orig ? [{ tag: "orig", value: asResultValue(rendered.orig) }] : []),
      ...(rendered.changed ? [{ tag: "changed", value: asResultValue(rendered.changed) }] : []),
      ...(rendered.oldContent !== undefined ? [{ tag: "oldContent", value: asResultValue(rendered.oldContent) }] : []),
      ...(rendered.newContent !== undefined ? [{ tag: "newContent", value: asResultValue(rendered.newContent) }] : []),
      ...(rendered.source ? [{ tag: "source", value: asResultValue(rendered.source) }] : []),
      ...(rendered.readOnly !== undefined ? [{ tag: "readOnly", value: rendered.readOnly }] : []),
      ...(rendered.context ? [{ tag: "context", value: asResultValue(rendered.context) }] : []),
    ];
    rs.addRecord(recordFields, rendered.display);
  }
  // Offline bundle: per-chunk ownership, once per unique edited text file.
  // Same engine `sd chunks` uses, so the bundle and the live read agree.
  if (bundle) {
    const seen = new Set<string>();
    for (const t of targets) {
      if (seen.has(t.depot) || t.action !== "edit" || t.type !== "text") {
        continue;
      }
      seen.add(t.depot);
      const headBytes = headBlobFor(repoRelPath(ctx, t)) ?? baseBlobForTarget(ctx, t, baseBlobs, headBlobFor, filtered) ?? null;
      if (headBytes === null || !fs.existsSync(t.abs)) {
        continue;
      }
      const repoRel = depotToRepoRel(t.depot);
      const resolution = readOwnershipResolution(ctx.repoRoot, t.depot);
      if (resolution.regions === null) {
        rs.addRecord([
          { tag: "kind", value: "ownership-warning" }, { tag: "path", value: repoRel },
          { tag: "status", value: "unresolved" }, { tag: "sourceToken", value: resolution.sourceToken },
          { tag: "diagnostics", value: asResultValue(resolution.status === "unresolved" ? resolution.diagnostics : []) },
        ]);
        continue;
      }
      const chunkRecords = checkpointChunkViews(resolution);
      for (const c of chunkRecords) {
        rs.addRecord(
          [
            { tag: "kind", value: "chunk" },
            { tag: "path", value: repoRel },
            { tag: "index", value: c.index },
            { tag: "worktreeStart", value: c.worktreeStart },
            { tag: "worktreeLines", value: c.worktreeLines },
            { tag: "headStart", value: c.headStart },
            { tag: "headLines", value: c.headLines },
            { tag: "cl", value: c.status === "resolved" ? c.cl : null },
            { tag: "status", value: c.status },
            { tag: "regionRef", value: c.regionRef },
            { tag: "sourceToken", value: c.sourceToken },
            { tag: "displayRanges", value: asResultValue(c.displayRanges) },
            { tag: "claims", value: asResultValue(c.status === "unresolved" ? c.claims : []) },
          ],
          `${repoRel}:${c.worktreeStart}` +
                (c.worktreeLines > 1 ? `-${c.worktreeStart + c.worktreeLines - 1}` : "") +
                ` - ${c.status === "resolved" ? `change ${c.cl}` : "unresolved ownership"}`,
        );
      }
    }
  }
  return rs;
}

function baseBlobForTarget(
  ctx: SdContext,
  target: { abs: string; haveRev: string },
  baseBlobs: Map<string, Buffer | null>,
  headBlobFor: (rel: string) => Buffer | null,
  filtered: Set<string>,
): Buffer | undefined {
  if (!target.haveRev || target.haveRev === "0") {
    return undefined;
  }
  if (isBlobId(target.haveRev)) {
    const rel = repoRelPath(ctx, target);
    // The other side of this diff is the working tree. Where a filter applies,
    // the stored blob is smudged into that same form first, because diffing
    // stored bytes against checkout bytes reports every line as changed.
    if (filtered.has(rel)) {
      return worktreeForm(ctx.repoRoot, rel, { blobSha: target.haveRev });
    }
    // A batch miss falls back to the single read so a missing or non-blob
    // object still throws the same fail-loud error it always did.
    return baseBlobs.get(target.haveRev) ?? pal.objects.catBlob(target.haveRev, ctx.repoRoot);
  }
  if (target.haveRev.toLowerCase() === "head") {
    return headBlobFor(repoRelPath(ctx, target)) ?? undefined;
  }
  throw new SodaError({ sdMessage: `soda: invalid have-revision ${target.haveRev}.` });
}

function repoRelPath(ctx: SdContext, target: { abs: string }): string {
  return path.relative(ctx.repoRoot, target.abs).split(path.sep).join("/");
}

function renderedClDiffToRecord(rendered: RenderedClDiff, includeKind: boolean) {
  const record: JsonObject = {
    path: depotToRepoRel(rendered.depotPath),
    action: rendered.action,
    oldPath: depotToRepoRel(rendered.oldPath),
    newPath: depotToRepoRel(rendered.newPath),
    format: rendered.format,
    additions: rendered.additions,
    deletions: rendered.deletions,
    diff: rendered.diff,
  };
  if (includeKind) {
    record.kind = "file";
  }
  if (rendered.change) {
    record.cl = rendered.change;
  }
  if (rendered.type) {
    record.type = rendered.type;
  }
  if (rendered.ocd !== undefined) {
    record.ocd = rendered.ocd;
  }
  if (rendered.depotSpec) {
    record.depotSpec = rendered.depotSpec;
  }
  if (rendered.baseRev !== undefined) {
    record.baseRev = rendered.baseRev;
  }
  if (rendered.mappedSpec) {
    record.mappedSpec = rendered.mappedSpec;
  }
  if (rendered.orig) {
    record.orig = rendered.orig;
  }
  if (rendered.changed) {
    record.changed = rendered.changed;
  }
  if (rendered.oldContent !== undefined) {
    record.oldContent = rendered.oldContent;
  }
  if (rendered.newContent !== undefined) {
    record.newContent = rendered.newContent;
  }
  if (rendered.source) {
    record.source = rendered.source;
  }
  if (rendered.readOnly !== undefined) {
    record.readOnly = rendered.readOnly;
  }
  if (rendered.context) {
    record.context = rendered.context;
  }
  return record;
}

function recordToResultFields(record: StreamPreviewRecord): { tag: string; value: ReturnType<typeof asResultValue> }[] {
  return Object.entries(record).map(([tag, value]) => ({ tag, value: asResultValue(value) }));
}

function isBlobId(value: string): boolean {
  return /^[0-9a-f]{40}$/.test(value) || /^[0-9a-f]{64}$/.test(value);
}

type RenderedDiffTarget = {
  depotPath: string;
  oldPath: string;
  newPath: string;
  action: string;
  change?: string;
  display: string;
  diff: string;
  format: string;
  additions: number;
  deletions: number;
  type?: string;
  ocd?: string;
  depotSpec?: string;
  baseRev?: number | null;
  mappedSpec?: string;
  orig?: unknown;
  changed?: unknown;
  oldContent?: string | null;
  newContent?: string | null;
  source?: unknown;
  readOnly?: boolean;
  context?: unknown;
};

function fallbackRenderedTarget(target: ClDiffTarget): RenderedDiffTarget {
  const relPath = depotToRepoRel(target.depotPath);
  return {
    depotPath: target.depotPath,
    oldPath: target.action === "add" ? "/dev/null" : relPath,
    newPath: target.action === "delete" ? "/dev/null" : relPath,
    action: target.action,
    change: target.change,
    display: `${relPath} (${target.action})`,
    diff: "",
    format: "text",
    additions: 0,
    deletions: 0,
  };
}

async function buildRevRangeDiffTargets(ctx: SdContext, fromSha: string, toSha: string): Promise<ClDiffTarget[]> {
  const items = await enumerateCommittedHistoryItems(ctx.repoRoot, fromSha, toSha);
  return items.map((item): ClDiffTarget => ({
    depotPath: item.repoRel,
    workspacePath: item.repoRel,
    action: item.action,
    type: item.type,
    baseBlob: item.oldBlob ?? undefined,
    targetBlob: item.newBlob ?? undefined,
    change: toSha,
  }));
}

// A trailing pathspec narrows the range diff to the named files. Wildcard args
// resolve against the changed set via expandPathArgs; literal args resolve
// through the same path policy the opened-file diff uses. An empty result for a
// non-empty pathspec is a loud failure so a typo never silently shows nothing.
function selectRangeTargetsByPathspec(targets: ClDiffTarget[], files: string[], ctx: SdContext): ClDiffTarget[] {
  if (files.length === 0) {
    return targets;
  }
  const absOf = (target: ClDiffTarget) => path.resolve(ctx.repoRoot, depotToRepoRel(target.depotPath));
  const refs: OpenedRef[] = targets.map((target) => ({ rel: depotToRepoRel(target.depotPath), abs: absOf(target) }));
  const { expanded, unmatched } = expandPathArgs(files, refs, invocationWorkingDir(ctx.globals));
  if (unmatched.length > 0) {
    throw new SodaError({ sdMessage: `soda: no changed files match ${unmatched.join(", ")}` });
  }
  const wanted = new Set(expanded.map((fileArg) => (path.isAbsolute(fileArg) ? path.resolve(fileArg) : resolveFileArg(fileArg, ctx))));
  const selected = targets.filter((target) => wanted.has(absOf(target)));
  if (selected.length === 0) {
    throw new SodaError({ sdMessage: `soda: no changed files match ${files.join(", ")}` });
  }
  return selected;
}

async function buildCommittedDiffTargets(ctx: SdContext, commitSha: string): Promise<ClDiffTarget[]> {
  const parent = pal.history.revParse(`${commitSha}^`, ctx.repoRoot);
  const baseTree = parent ?? makeEmptyTree(ctx.repoRoot);
  const items = await enumerateCommittedHistoryItems(ctx.repoRoot, baseTree, commitSha);
  return items.map((item): ClDiffTarget => ({
    depotPath: item.repoRel,
    workspacePath: item.repoRel,
    action: item.action,
    type: item.type,
    baseBlob: item.oldBlob ?? undefined,
    targetBlob: item.newBlob ?? undefined,
    change: commitSha,
  }));
}

async function buildStreamPreviewDiffTargets(
  ctx: SdContext,
  requestedStreamName: string,
  perf?: PerfRecorder,
  options: { manifestOnly?: boolean } = {},
): Promise<{ diffTargets: ClDiffTarget[]; head: string | null; streamName: string }> {
  const streamName = await runPerfSpanAsync(perf, "vdiff:stream-preview:resolve-stream-name", async () =>
    resolveRequestedStreamName(ctx, requestedStreamName),
  );
  const defaultHead = readHeadDirect(ctx.repoRoot);
  const defaultTip = defaultHead.sha ?? null;
  const tipSha = await runPerfSpanAsync(perf, "vdiff:stream-preview:resolve-tip", async () =>
    resolveStreamTipSha(ctx.repoRoot, streamName, defaultTip),
  );
  const origin = runPerfSpan(perf, "vdiff:stream-preview:resolve-base", () => resolveStreamOrigin(ctx, streamName));
  const originTip = origin.originRef ? pal.history.revParse(origin.originRef, ctx.repoRoot) : null;
  const previewTarget = runPerfSpan(perf, "vdiff:stream-preview:resolve-target", () =>
    resolveStreamPreviewTarget({
      repoRoot: ctx.repoRoot,
      streamName,
      defaultTip,
      tip: tipSha,
      defaultBaseRef: null,
      baseSha: origin.baseSha,
      originTip,
      remoteBaseRef: null,
    }),
  );

  const baseTree = previewTarget.base ?? makeEmptyTree(ctx.repoRoot);
  const tipTree = previewTarget.tip ?? defaultTip ?? makeEmptyTree(ctx.repoRoot);
  const items = await runPerfSpanAsync(perf, "vdiff:stream-preview:enumerate-history", async () =>
    options.manifestOnly
      ? enumerateCommittedHistoryManifestItems(ctx.repoRoot, baseTree, tipTree, perf)
      : enumerateCommittedHistoryItems(ctx.repoRoot, baseTree, tipTree, perf),
  );
  const diffTargets = new Map<string, ClDiffTarget>();

  for (const item of items) {
    const target: ClDiffTarget = {
      depotPath: item.repoRel,
      workspacePath: item.repoRel,
      action: item.action,
      type: item.type,
      // Stream identity is meta.previewStream / meta.stream. Reusing the stream
      // name as cl made every whole-stream file look like a pending changelist.
      change: DEFAULT_CL,
    };
    if ("oldBlob" in item && Buffer.isBuffer(item.oldBlob)) {
      target.baseBlob = item.oldBlob;
    }
    if ("newBlob" in item && Buffer.isBuffer(item.newBlob)) {
      target.targetBlob = item.newBlob;
    }
    diffTargets.set(item.repoRel, target);
  }

  const shouldOverlay = await runPerfSpanAsync(perf, "vdiff:stream-preview:overlay-check", async () =>
    shouldOverlayPendingForStream(ctx, streamName, tipSha, defaultTip),
  );
  if (shouldOverlay) {
    runPerfSpan(perf, "vdiff:stream-preview:overlay-pending", () =>
      overlayPendingStreamTargets(ctx, streamName, baseTree, diffTargets),
    );
  }

  return {
    head: previewTarget.tip,
    streamName,
    diffTargets: runPerfSpan(perf, "vdiff:stream-preview:sort-targets", () =>
      [...diffTargets.values()].sort((a, b) => depotToRepoRel(a.depotPath).localeCompare(depotToRepoRel(b.depotPath))),
    ),
  };
}

async function resolveStreamTipSha(repoRoot: string, streamName: string, fallback: string | null): Promise<string | null> {
  if (streamName === DEFAULT_STREAM) {
    return fallback;
  }
  const direct = pal.history.revParse(streamName, repoRoot);
  if (direct) {
    return direct;
  }
  const streamRef = pal.history.revParse(`refs/sd/streams/${streamName}`, repoRoot);
  if (streamRef) {
    return streamRef;
  }
  const refs = pal.history.revParse(`refs/heads/${streamName}`, repoRoot);
  if (refs) {
    return refs;
  }
  return fallback;
}

async function resolveRequestedStreamName(ctx: SdContext, streamName: string): Promise<string> {
  if (streamName === ".") {
    let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
    if (streams.current[ctx.wtName] === undefined) {
      streams = await mutateStreams(ctx.workspaceDir, (s) => {
        if (s.current[ctx.wtName] === undefined) {
          s.current[ctx.wtName] = DEFAULT_STREAM;
        }
      });
    }
    return currentStream(streams, ctx.wtName);
  }
  return streamName;
}

type ResolveStreamOriginResultContract = { baseSha: string | null; originRef: string | null };
function resolveStreamOrigin(ctx: SdContext, streamName: string): ResolveStreamOriginResultContract {
  const registry = readGlobalSidequests(ctx.homeDir);
  const entry = Object.values(registry.sidequests).find(
    (sidequest) => sidequest.stream === streamName && sidequest.state !== "orphaned",
  );
  return { baseSha: entry?.baseSha ?? null, originRef: entry?.originRef ?? null };
}

function makeEmptyTree(repoRoot: string): string {
  const r = pal.commit.mktree(repoRoot);
  if (r.status !== 0) {
    throw new SodaError({ sdMessage: `soda: could not construct an empty tree for ${repoRoot}: ${r.stderr.trim()}` });
  }
  return r.stdout.trim();
}

async function shouldOverlayPendingForStream(ctx: SdContext, streamName: string, streamTip: string | null, currentTip: string | null): Promise<boolean> {
  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === undefined) {
    streams = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === undefined) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  const activeStream = currentStream(streams, ctx.wtName);
  return streamName === activeStream || (streamTip !== null && currentTip !== null && streamTip === currentTip);
}

function overlayPendingStreamTargets(
  ctx: SdContext,
  _streamName: string,
  baseTree: string,
  diffTargets: Map<string, ClDiffTarget>,
): void {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  for (const [cl, ch] of orderedChangelists(pending.changelists)) {
    for (const f of ch.files) {
      const repoRel = depotToRepoRel(f.depotPath);
      const baseBlob = readTreeBlob(ctx.repoRoot, baseTree, repoRel);
      const targetBlob = f.action === "delete" || !fs.existsSync(f.workspacePath) ? null : fs.readFileSync(f.workspacePath);

      if (baseBlob === null && targetBlob === null) {
        diffTargets.delete(repoRel);
        continue;
      }
      if (baseBlob !== null && targetBlob !== null && baseBlob.equals(targetBlob)) {
        diffTargets.delete(repoRel);
        continue;
      }

      diffTargets.set(repoRel, {
        depotPath: f.depotPath,
        workspacePath: f.workspacePath,
        action: baseBlob === null ? "add" : targetBlob === null ? "delete" : "edit",
        type: f.type,
        baseBlob: baseBlob ?? undefined,
        targetBlob: targetBlob ?? undefined,
        // Keep the real pending CL so multi-CL chrome can group files.
        change: cl || DEFAULT_CL,
      });
    }
  }
}

function readTreeBlob(repoRoot: string, treeish: string, repoRel: string): Buffer | null {
  const r = pal.objects.showBlob(`${treeish}:${repoRel}`, repoRoot);
  if (r.status !== 0) {
    return null;
  }
  return r.stdout;
}

function runPerfSpan<T>(perf: PerfRecorder | undefined, name: string, callback: () => T): T {
  if (!perf) {
    return callback();
  }
  perf.startSpan(name);
  try {
    return callback();
  } finally {
    perf.endSpan(name);
  }
}

async function runPerfSpanAsync<T>(perf: PerfRecorder | undefined, name: string, callback: () => Promise<T>): Promise<T> {
  if (!perf) {
    return callback();
  }
  perf.startSpan(name);
  try {
    return await callback();
  } finally {
    perf.endSpan(name);
  }
}

function startPerfMilestone(perf: PerfRecorder | undefined, name: string): (() => void) | undefined {
  if (!perf) {
    return undefined;
  }
  perf.startSpan(name);
  return () => perf.endSpan(name);
}

function asResultValue<TUnparsed>(value: TUnparsed): string | number | boolean | null {
  return /* SAFETY: asserted as never. */ value as never;
}

function firstDescriptionLine(description: string): string {
  for (const line of description.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (trimmed) {
      return trimmed;
    }
  }
  return "";
}

function changeHeader(cl: string, changelist: PendingChangelist): string {
  const desc = firstDescriptionLine(changelist.description);
  const suffix = desc ? `: ${desc}` : "";
  return `==== Change ${cl}${suffix} ====\n\n`;
}

export function orderedChangelists(changelists: Record<string, PendingChangelist>): Array<[string, PendingChangelist]> {
  return Object.entries(changelists)
    .filter(([, changelist]) => changelist.files.length > 0)
    .sort(([left], [right]) => {
      if (left === DEFAULT_CL && right !== DEFAULT_CL) {
        return 1;
      }
      if (right === DEFAULT_CL && left !== DEFAULT_CL) {
        return -1;
      }
      return left < right ? -1 : left > right ? 1 : 0;
    });
}
