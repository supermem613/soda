import type { VdiffRecord } from "./records.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

export interface ReviewFileIndexEntry {
  id: string;
  path: string;
  cl: string;
  action: string;
  name: string;
  pathContext: string;
  additions: number | null;
  deletions: number | null;
}

export interface ReviewFileIndex {
  files: ReviewFileIndexEntry[];
  total: number;
}

export function getReviewFiles(bundle: readonly VdiffRecord[]): VdiffRecord[] {
  return (/* SAFETY: asserted as VdiffRecord[]. */ (bundle ?? []).filter((record) => String(record.kind ?? "") === "file") as VdiffRecord[])
    .sort(compareReviewFiles);
}

function compareReviewFiles(a: VdiffRecord, b: VdiffRecord): number {
  const pathCompare = normalizePath(getReviewFilePath(a)).localeCompare(normalizePath(getReviewFilePath(b)));
  if (pathCompare !== 0) {
    return pathCompare;
  }
  return getReviewFileCl(a).localeCompare(getReviewFileCl(b));
}

function normalizePath(path: string): string {
  return path.split("\\").join("/");
}

export function getReviewFilePath(file: VdiffRecord): string {
  return isRuntimeString(file.path) ? file.path : "";
}

export function getReviewFileCl(file: VdiffRecord): string {
  return isRuntimeString(file.cl) && file.cl ? file.cl : "default";
}

export function getReviewFileAction(file: VdiffRecord): string {
  return isRuntimeString(file.action) ? file.action : "";
}

function coerceCount<TUnparsed>(value: TUnparsed): number | null {
  if (isRuntimeNumber(value) && Number.isFinite(value)) {
    return value;
  }
  if (isRuntimeString(value) && value.trim()) {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

export function getReviewFileName(file: VdiffRecord): string {
  const path = getReviewFilePath(file);
  const normalized = normalizePath(path);
  const lastSlash = normalized.lastIndexOf("/");
  return lastSlash >= 0 ? normalized.slice(lastSlash + 1) : normalized;
}

export function getReviewFilePathContext(file: VdiffRecord): string {
  const path = getReviewFilePath(file);
  const normalized = normalizePath(path);
  const lastSlash = normalized.lastIndexOf("/");
  return lastSlash > 0 ? normalized.slice(0, lastSlash) : "";
}

export function getReviewFileAdditions(file: VdiffRecord): number | null {
  const record = /* SAFETY: asserted as JsonObject. */ file as JsonObject;
  const direct = coerceCount(record.additions);
  if (direct !== null) {
    return direct;
  }
  const stats = record.stats;
  if (stats && isObjectOrNull(stats)) {
    const nested = coerceCount((/* SAFETY: asserted as JsonObject. */ stats as JsonObject).additions);
    if (nested !== null) {
      return nested;
    }
  }
  return null;
}

export function getReviewFileDeletions(file: VdiffRecord): number | null {
  const record = /* SAFETY: asserted as JsonObject. */ file as JsonObject;
  const direct = coerceCount(record.deletions);
  if (direct !== null) {
    return direct;
  }
  const stats = record.stats;
  if (stats && isObjectOrNull(stats)) {
    const nested = coerceCount((/* SAFETY: asserted as JsonObject. */ stats as JsonObject).deletions);
    if (nested !== null) {
      return nested;
    }
  }
  return null;
}

export function createReviewFileIdentifier(file: VdiffRecord): string {
  return getReviewFileCl(file) + String.fromCharCode(10) + getReviewFilePath(file);
}

/** Stable id for any controller-selectable record (file, merge, mergeChunk). */
export function createReviewSelectableIdentifier(record: VdiffRecord): string {
  const kind = String(record.kind ?? "");
  const nl = String.fromCharCode(10);
  if (kind === "file") {
    return createReviewFileIdentifier(record);
  }
  if (kind === "mergeChunk") {
    const ordinal = isRuntimeNumber(record.ordinal)
      ? String(record.ordinal)
      : String(record.chunk ?? "");
    return ["mergeChunk", getReviewFilePath(record), ordinal].join(nl);
  }
  if (kind === "merge") {
    return ["merge", getReviewFilePath(record)].join(nl);
  }
  return [kind, getReviewFilePath(record)].join(nl);
}

export function buildReviewFileIndex(bundle: readonly VdiffRecord[]): ReviewFileIndex {
  const files = getReviewFiles(bundle).map((file) => ({
    id: createReviewFileIdentifier(file),
    path: getReviewFilePath(file),
    cl: getReviewFileCl(file),
    action: getReviewFileAction(file),
    name: getReviewFileName(file),
    pathContext: getReviewFilePathContext(file),
    additions: getReviewFileAdditions(file),
    deletions: getReviewFileDeletions(file),
  }));
  return { files, total: files.length };
}
