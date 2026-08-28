/**
 * Structure-first projection for agent-facing `sd review show`.
 *
 * WHY: agents need file identity and stats without loading full patch text by
 * default. Patch bodies stay opt-in so list/show stay cheap on large reviews.
 */

import type { ReviewFileIndexEntry } from "./fileIndex.js";
import { buildReviewFileIndex } from "./fileIndex.js";
import type { VdiffRecord } from "./records.js";
import { REVIEW_SESSION_SCHEMA_VERSION } from "./sessionStore.js";

export interface ReviewStructureFile {
  id: string;
  path: string;
  cl: string;
  action: string;
  additions: number | null;
  deletions: number | null;
}

export interface ReviewSessionStructure {
  schemaVersion: typeof REVIEW_SESSION_SCHEMA_VERSION;
  sessionId: string;
  generatedAt: string;
  files: ReviewStructureFile[];
}

export function buildReviewSessionStructure(input: {
  sessionId: string;
  records: readonly VdiffRecord[];
  generatedAt?: string;
}): ReviewSessionStructure {
  const index = buildReviewFileIndex(input.records);
  return {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    sessionId: input.sessionId,
    generatedAt: input.generatedAt ?? new Date().toISOString(),
    files: index.files.map(toStructureFile),
  };
}

export function filterReviewStructureFiles(
  structure: ReviewSessionStructure,
  fileFilter?: string,
): ReviewStructureFile[] {
  if (!fileFilter) {
    return structure.files;
  }
  const needle = normalizePath(fileFilter);
  return structure.files.filter((file) => {
    const path = normalizePath(file.path);
    return path === needle || path.endsWith(`/${needle}`) || file.id === fileFilter;
  });
}

function toStructureFile(entry: ReviewFileIndexEntry): ReviewStructureFile {
  return {
    id: entry.id,
    path: entry.path,
    cl: entry.cl,
    action: entry.action,
    additions: entry.additions,
    deletions: entry.deletions,
  };
}

function normalizePath(value: string): string {
  return value.split("\\").join("/").replace(/^\.\//, "");
}
