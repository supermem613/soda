import type { VdiffRecord } from "../review/records.js";
import {
  createReviewFileIdentifier,
  getReviewFileAction,
  getReviewFileAdditions,
  getReviewFileCl,
  getReviewFileDeletions,
  getReviewFileName,
  getReviewFilePath,
  getReviewFilePathContext,
  getReviewFiles,
} from "../review/fileIndex.js";

export function getReviewStreamFiles(bundle: readonly VdiffRecord[]): VdiffRecord[] {
  return getReviewFiles(bundle);
}

export function getReviewStreamFilePath(file: VdiffRecord): string {
  return getReviewFilePath(file);
}

export function getReviewStreamFileCl(file: VdiffRecord): string {
  return getReviewFileCl(file);
}

export function getReviewStreamFileAction(file: VdiffRecord): string {
  return getReviewFileAction(file);
}

export function getReviewStreamFileName(file: VdiffRecord): string {
  return getReviewFileName(file);
}

export function getReviewStreamFilePathContext(file: VdiffRecord): string {
  return getReviewFilePathContext(file);
}

export function getReviewStreamFileAdditions(file: VdiffRecord): number | null {
  return getReviewFileAdditions(file);
}

export function getReviewStreamFileDeletions(file: VdiffRecord): number | null {
  return getReviewFileDeletions(file);
}

export function createReviewStreamFileIdentifier(file: VdiffRecord): string {
  return createReviewFileIdentifier(file);
}

export function buildReviewStreamFileId(file: VdiffRecord): string {
  const path = encodeURIComponent(getReviewFilePath(file));
  const cl = encodeURIComponent(getReviewFileCl(file));
  return `review-stream-${cl}-${path}`;
}

export function buildReviewStreamJumpTargetId(file: VdiffRecord): string {
  return `${buildReviewStreamFileId(file)}-jump`;
}
