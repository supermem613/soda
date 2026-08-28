import path from "node:path";
import type { SdContext } from "../context.js";
import type { PerfRecorder } from "../platform/perf.js";
import type { BlameRecord } from "../vdiff/blame.js";
import type { VdiffRecord } from "./records.js";
import type { JsonValue } from "../domain/json.js";
import { isRuntimeString } from "../domain/runtime-type.js";

export interface VdiffProviderOptions {
  ctx: SdContext;
  activeDiffOptions: { c?: string; stream?: string };
  resolvedSource?: {
    kind: "stream" | "changelist" | "commit" | "dpk";
    id: string;
    stream?: string;
    c?: string;
    dpkPath?: string;
  };
  committedPreviewMode: boolean;
  ellipsisAlias: boolean;
  historyDepth: number;
  perf?: PerfRecorder;
  operations: VdiffProviderOperations;
}

export interface VdiffProviderOperations {
  buildDiffResultSet: typeof import("../commands/diff.js").buildDiffResultSet;
  buildStreamPreviewFileRecords: typeof import("../commands/diff.js").buildStreamPreviewFileRecords;
  buildStreamPreviewManifestRecords: typeof import("../commands/diff.js").buildStreamPreviewManifestRecords;
  listSubmittedHistory: typeof import("../commands/history.js").listSubmittedHistory;
  readHeadDirect: typeof import("../git/head.js").readHeadDirect;
  blameRenderedContent: typeof import("../vdiff/blame.js").blameRenderedContent;
  selectBlameContent: typeof import("../vdiff/blame.js").selectBlameContent;
  buildMergeRecords: typeof import("../vdiff/mergeRecords.js").buildMergeRecords;
  enrichVdiffMeta: typeof import("../vdiff/bundle.js").enrichVdiffMeta;
  manifestFileRecords: typeof import("../vdiff/bundle.js").manifestFileRecords;
  expandVdiffRecords: typeof import("../vdiff/expandDiff.js").expandVdiffRecords;
  readPending: typeof import("../workspace/pending.js").readPending;
  repoRelative: typeof import("../runtime.js").repoRelative;
  startPerfMilestone: <TUnparsed>(
    perf: PerfRecorder | undefined,
    name: string,
    payload?: TUnparsed,
  ) => (() => void) | undefined;
  applyVdiffSourceMeta: (
    records: VdiffRecord[],
    source: VdiffProviderOptions["resolvedSource"],
  ) => VdiffRecord[];
  resultSetToRecords: (
    rs: import("../domain/ResultSet.js").ResultSet,
  ) => VdiffRecord[];
}

export interface VdiffProviders {
  getBundle: () => VdiffRecord[] | Promise<VdiffRecord[]>;
  getManifest: () => VdiffRecord[] | Promise<VdiffRecord[]>;
  getFile: ((path: string, cl: string) => VdiffRecord[] | Promise<VdiffRecord[]>) | undefined;
  getBlame: ((path: string, cl: string, side: string) => BlameRecord[] | Promise<BlameRecord[]>) | undefined;
  getSources: (() => VdiffSource[] | Promise<VdiffSource[]>) | undefined;
  getSource: ((id: string) => VdiffRecord[] | Promise<VdiffRecord[]>) | undefined;
}

export interface VdiffSource {
  id: string;
  label: string;
  date?: string;
  user?: string;
  [key: string]: JsonValue | undefined;
}

export function createVdiffProviders(options: VdiffProviderOptions): VdiffProviders {
  const ctx = options.ctx;
  const activeDiffOptions = options.activeDiffOptions;
  const resolvedSource = options.resolvedSource;
  const committedPreviewMode = options.committedPreviewMode;
  const ellipsisAlias = options.ellipsisAlias;
  const historyDepth = options.historyDepth;
  const perf = options.perf;
  const operations = options.operations;

  const getBundle = async () => {
    const finishGetBundle = operations.startPerfMilestone(perf, "vdiff:get-bundle");
    try {
      const finishDiffResultSet = operations.startPerfMilestone(perf, "vdiff:diff-result-set");
      let diffRecords: VdiffRecord[];
      try {
        diffRecords = operations.resultSetToRecords(await operations.buildDiffResultSet(
          ctx,
          [],
          activeDiffOptions,
          true,
          { fullText: true, inProcessFullContext: true, perf },
        ));
      } finally {
        finishDiffResultSet?.();
      }

      const finishMergeRecords = operations.startPerfMilestone(perf, "vdiff:merge-records");
      let mergeRecords: VdiffRecord[];
      try {
        mergeRecords = operations.buildMergeRecords(ctx);
      } finally {
        finishMergeRecords?.();
      }

      const finishEnrichMeta = operations.startPerfMilestone(perf, "vdiff:enrich-meta");
      try {
        return operations.applyVdiffSourceMeta(operations.enrichVdiffMeta([...diffRecords, ...mergeRecords], ctx), resolvedSource);
      } finally {
        finishEnrichMeta?.();
      }
    } finally {
      finishGetBundle?.();
    }
  };

  const getManifest = async (): Promise<VdiffRecord[]> => {
    if (committedPreviewMode) {
      return getBundle();
    }
    if (activeDiffOptions.stream) {
      return operations.applyVdiffSourceMeta(operations.enrichVdiffMeta(await operations.buildStreamPreviewManifestRecords(ctx, activeDiffOptions.stream, perf), ctx), resolvedSource);
    }
    const pending = operations.readPending(ctx.workspaceDir, ctx.wtName);
    const head = operations.readHeadDirect(ctx.repoRoot).sha ?? "";
    return operations.applyVdiffSourceMeta(operations.enrichVdiffMeta([
      { kind: "meta", head },
      ...operations.manifestFileRecords(pending),
      ...operations.buildMergeRecords(ctx),
    ], ctx), resolvedSource);
  };

  const getFile = committedPreviewMode
    ? undefined
    : async (filePath: string, cl: string): Promise<VdiffRecord[]> => {
      const requestedPath = path.isAbsolute(filePath) ? operations.repoRelative(filePath, ctx) : filePath;
      if (activeDiffOptions.stream) {
        return [await operations.buildStreamPreviewFileRecords(ctx, activeDiffOptions.stream, requestedPath, perf)];
      }
      const records = operations.resultSetToRecords(await operations.buildDiffResultSet(
        ctx,
        [requestedPath],
        { c: cl, stream: activeDiffOptions.stream },
        true,
        { fullText: true, inProcessFullContext: true },
      ));
      return operations.expandVdiffRecords(records).filter((record) => record.kind === "file" && String(record.path ?? "") === requestedPath);
    };

  const getBlame = committedPreviewMode
    ? undefined
    : async (filePath: string, cl: string, side: string): Promise<BlameRecord[]> => {
      const files = await getFile?.(filePath, cl);
      const record = files?.find((entry) => entry.kind === "file" && String(entry.path ?? "") === filePath);
      if (!record || record.kind !== "file") {
        throw new Error(`vdiff blame is unavailable for ${filePath} in ${cl}`);
      }
      const content = operations.selectBlameContent(record, side);
      if (!isRuntimeString(content)) {
        throw new Error(`vdiff blame is unsupported for ${side} side of ${filePath}`);
      }
      const repoRelPath = path.isAbsolute(filePath)
        ? operations.repoRelative(filePath, ctx)
        : operations.repoRelative(path.join(ctx.repoRoot, filePath), ctx);
      return operations.blameRenderedContent(content, { cwd: ctx.repoRoot, repoRelPath });
    };

  const getSources = ellipsisAlias
    ? (): VdiffSource[] => operations.listSubmittedHistory(ctx.repoRoot, historyDepth).map((entry) => ({
      id: entry.cl,
      label: entry.description,
      date: entry.date,
      user: entry.user,
    }))
    : undefined;

  const getSource = ellipsisAlias
    ? async (id: string): Promise<VdiffRecord[]> =>
      operations.applyVdiffSourceMeta(
        operations.enrichVdiffMeta(operations.resultSetToRecords(await operations.buildDiffResultSet(
          ctx,
          [],
          { c: id },
          true,
          { fullText: true, inProcessFullContext: true, perf },
        )), ctx),
        { kind: "commit", id, c: id },
      )
    : undefined;

  return { getBundle, getManifest, getFile, getBlame, getSources, getSource };
}
