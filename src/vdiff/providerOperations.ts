import { buildDiffResultSet, buildStreamPreviewFileRecords, buildStreamPreviewManifestRecords } from "../commands/diff.js";
import { listSubmittedHistory } from "../commands/history.js";
import type { ResultField, ResultSet } from "../domain/ResultSet.js";
import { readHeadDirect } from "../git/head.js";
import type { PerfRecorder } from "../platform/perf.js";
import { repoRelative } from "../runtime.js";
import { readPending } from "../workspace/pending.js";
import { blameRenderedContent, selectBlameContent } from "./blame.js";
import { buildMergeRecords } from "./mergeRecords.js";
import { enrichVdiffMeta, manifestFileRecords, sortVdiffFileRecords } from "./bundle.js";
import { expandVdiffRecords } from "./expandDiff.js";
import type { VdiffProviderOperations, VdiffProviderOptions } from "../review/providers.js";
import type { VdiffRecord } from "../review/records.js";

export function createVdiffProviderOperations(): VdiffProviderOperations {
  return {
    buildDiffResultSet,
    buildStreamPreviewFileRecords,
    buildStreamPreviewManifestRecords,
    listSubmittedHistory,
    readHeadDirect,
    blameRenderedContent,
    selectBlameContent,
    buildMergeRecords,
    enrichVdiffMeta,
    manifestFileRecords,
    expandVdiffRecords,
    readPending,
    repoRelative,
    startPerfMilestone,
    applyVdiffSourceMeta,
    resultSetToRecords,
  };
}

export function startPerfMilestone<TUnparsed>(
  perf: PerfRecorder | undefined,
  name: string,
  payload?: TUnparsed,
): (() => void) | undefined {
  if (!perf) {
    return undefined;
  }
  perf.recordEvent(name, payload);
  perf.startSpan(name, payload);
  return () => perf.endSpan(name, payload);
}

export function applyVdiffSourceMeta(
  records: VdiffRecord[],
  source: VdiffProviderOptions["resolvedSource"],
): VdiffRecord[] {
  if (!source) {
    return records;
  }
  const next = [...records];
  type MetaValueContract = {
    sourceKind: string;
    sourceId: string;
    previewKind?: string;
    previewStream?: string;
    previewCommit?: string;
  };
const meta: MetaValueContract = {
    sourceKind: source.kind,
    sourceId: source.id,
  };
  if (source.kind === "stream") {
    meta.previewKind = "stream";
    meta.previewStream = source.id;
  }
  if (source.kind === "commit") {
    meta.previewKind = "commit";
    meta.previewCommit = source.id;
  }
  const metaIndex = next.findIndex((record) => record.kind === "meta");
  if (metaIndex >= 0) {
    next[metaIndex] = { ...next[metaIndex], ...meta };
  } else {
    next.unshift({ kind: "meta", ...meta });
  }
  return next;
}

export function resultSetToRecords(rs: ResultSet): VdiffRecord[] {
  return sortVdiffFileRecords(rs.records.map((record) => {
    const out: VdiffRecord = {};
    for (const field of record.fields) {
      addField(out, field);
    }
    return out;
  }));
}

function addField(out: VdiffRecord, field: ResultField): void {
  const existing = out[field.tag];
  if (existing === undefined) {
    out[field.tag] = field.value;
  } else if (Array.isArray(existing)) {
    existing.push(field.value);
  } else {
    out[field.tag] = [existing, field.value];
  }
}
