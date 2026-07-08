import type { VdiffRecord } from "./html.js";

export function getReviewStreamFiles(bundle: readonly VdiffRecord[]): VdiffRecord[] {
  return (bundle ?? []).filter((record) => String(record.kind ?? "") === "file") as VdiffRecord[];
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
