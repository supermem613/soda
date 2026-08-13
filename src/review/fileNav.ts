import type { ReviewFileIndex, ReviewFileIndexEntry } from "./fileIndex.js";

export type ReviewFileQueryTarget = Pick<
  ReviewFileIndexEntry,
  "id" | "path" | "cl" | "name" | "pathContext" | "action"
>;

export interface FilteredReviewFileIndex extends ReviewFileIndex {
  /** Entries that remain after the query. */
  files: ReviewFileIndexEntry[];
  /** Full unfiltered count (completeness denominator). */
  total: number;
  /** Visible count after the query. */
  visible: number;
}

export function normalizeReviewFileQuery(query: string): string {
  return String(query ?? "").trim().toLowerCase();
}

export function reviewFileMatchesQuery(
  entry: ReviewFileQueryTarget,
  query: string,
): boolean {
  const needle = normalizeReviewFileQuery(query);
  if (!needle) {
    return true;
  }
  const haystacks = [entry.path, entry.name, entry.pathContext, entry.cl, entry.action, entry.id]
    .map((value) => String(value ?? "").toLowerCase());
  return haystacks.some((haystack) => haystack.includes(needle));
}

export function filterReviewFileIndex(
  index: ReviewFileIndex,
  query: string,
): FilteredReviewFileIndex {
  const files = index.files.filter((entry) => reviewFileMatchesQuery(entry, query));
  return {
    files,
    total: index.total,
    visible: files.length,
  };
}

export type ReviewCompletenessStyle = "chrome" | "short";

export function formatReviewFileCompleteness(
  position: number,
  total: number,
  style: ReviewCompletenessStyle = "chrome",
): string {
  const safeTotal = Math.max(0, Math.floor(total));
  if (safeTotal <= 0) {
    return style === "short" ? "NO FILES" : "0 of 0 changed files";
  }
  const safePosition = Math.min(safeTotal, Math.max(1, Math.floor(position)));
  if (style === "short") {
    return "FILE " + safePosition + "/" + safeTotal;
  }
  return safePosition + " of " + safeTotal + " changed files";
}

export function stepReviewFileSelection(
  index: number,
  total: number,
  delta: number,
): number {
  const safeTotal = Math.max(0, Math.floor(total));
  if (safeTotal <= 0) {
    return 0;
  }
  const start = Number.isFinite(index) ? Math.floor(index) : 0;
  const step = Number.isFinite(delta) ? Math.floor(delta) : 0;
  return ((start + step) % safeTotal + safeTotal) % safeTotal;
}

export function formatUnmodifiedGapLabel(count: number): string {
  const safe = Math.max(0, Math.floor(count));
  return safe + " unmodified line" + (safe === 1 ? "" : "s");
}
