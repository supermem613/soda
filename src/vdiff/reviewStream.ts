import type { VdiffRecord } from "../review/records.js";

export function getReviewStreamFiles(bundle: readonly VdiffRecord[]): VdiffRecord[] {
  return ((bundle ?? []).filter((record) => String(record.kind ?? "") === "file") as VdiffRecord[]).sort(compareReviewStreamFiles);
}

function compareReviewStreamFiles(a: VdiffRecord, b: VdiffRecord): number {
  const pathCompare = normalizePath(getReviewStreamFilePath(a)).localeCompare(normalizePath(getReviewStreamFilePath(b)));
  if (pathCompare !== 0) {
    return pathCompare;
  }
  return getReviewStreamFileCl(a).localeCompare(getReviewStreamFileCl(b));
}

function normalizePath(path: string): string {
  return path.replace(/\\/g, "/");
}

export function getReviewStreamFilePath(file: VdiffRecord): string {
  return typeof file.path === "string" ? file.path : "";
}

export function getReviewStreamFileCl(file: VdiffRecord): string {
  return typeof file.cl === "string" && file.cl ? file.cl : "default";
}

export function getReviewStreamFileAction(file: VdiffRecord): string {
  return typeof file.action === "string" ? file.action : "";
}

function coerceCount(value: unknown): number | null {
  if (typeof value === "number" && Number.isFinite(value)) {
    return value;
  }
  if (typeof value === "string" && value.trim()) {
    const parsed = Number(value);
    return Number.isFinite(parsed) ? parsed : null;
  }
  return null;
}

export function getReviewStreamFileName(file: VdiffRecord): string {
  const path = getReviewStreamFilePath(file);
  const normalized = normalizePath(path);
  const lastSlash = normalized.lastIndexOf("/");
  return lastSlash >= 0 ? normalized.slice(lastSlash + 1) : normalized;
}

export function getReviewStreamFilePathContext(file: VdiffRecord): string {
  const path = getReviewStreamFilePath(file);
  const normalized = normalizePath(path);
  const lastSlash = normalized.lastIndexOf("/");
  return lastSlash > 0 ? normalized.slice(0, lastSlash) : "";
}

export function getReviewStreamFileAdditions(file: VdiffRecord): number | null {
  const record = file as Record<string, unknown>;
  const direct = coerceCount(record.additions);
  if (direct !== null) {
    return direct;
  }
  const stats = record.stats;
  if (stats && typeof stats === "object") {
    const nested = coerceCount((stats as Record<string, unknown>).additions);
    if (nested !== null) {
      return nested;
    }
  }
  return null;
}

export function getReviewStreamFileDeletions(file: VdiffRecord): number | null {
  const record = file as Record<string, unknown>;
  const direct = coerceCount(record.deletions);
  if (direct !== null) {
    return direct;
  }
  const stats = record.stats;
  if (stats && typeof stats === "object") {
    const nested = coerceCount((stats as Record<string, unknown>).deletions);
    if (nested !== null) {
      return nested;
    }
  }
  return null;
}

export function createReviewStreamFileIdentifier(file: VdiffRecord): string {
  return `${getReviewStreamFileCl(file)}\n${getReviewStreamFilePath(file)}`;
}

export function buildReviewStreamFileId(file: VdiffRecord): string {
  const path = encodeURIComponent(getReviewStreamFilePath(file));
  const cl = encodeURIComponent(getReviewStreamFileCl(file));
  return `review-stream-${cl}-${path}`;
}

export function buildReviewStreamJumpTargetId(file: VdiffRecord): string {
  return `${buildReviewStreamFileId(file)}-jump`;
}
