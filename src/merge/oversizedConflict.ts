import { blobSize, lookupBlobAt } from "../git/plumbing.js";
import { SodaError } from "../errors.js";

/**
 * Max bytes for any one merge side when materializing a carried conflict.
 *
 * Measured: eidos `sd sync` after POR rewrite hung on "comparing local branch"
 * while loading multi-10MB POR sides into mergeTips and base64-encoding them
 * into conflicts.json (~54MB). Three sides + markers + base64 expand to about
 * 4x one side in memory and on disk. 8 MiB keeps ordinary source-file conflicts
 * materializable and refuses the POR-class hang.
 */
export const MAX_CONFLICT_SIDE_BYTES = 8 * 1024 * 1024;

export interface OversizedConflictPath {
  path: string;
  maxBytes: number;
}

/** True when a single blob side is too large to carry as base64 conflict sides. */
export function isOversizedConflictSide(bytes: number): boolean {
  return bytes > MAX_CONFLICT_SIDE_BYTES;
}

/**
 * Paths among `conflictPaths` whose base/ours/theirs blob exceeds the
 * materialize ceiling. Sizes come from `cat-file -s` only — never blob content.
 */
export function listOversizedConflictPaths(
  repoRoot: string,
  base: string | null,
  ours: string,
  theirs: string,
  conflictPaths: readonly string[],
): OversizedConflictPath[] {
  const out: OversizedConflictPath[] = [];
  for (const conflictPath of conflictPaths) {
    let maxBytes = 0;
    for (const tip of [base, ours, theirs]) {
      if (!tip) {
        continue;
      }
      const sha = lookupBlobAt(tip, conflictPath, repoRoot);
      if (!sha) {
        continue;
      }
      const size = blobSize(sha, repoRoot);
      if (size > maxBytes) {
        maxBytes = size;
      }
    }
    if (isOversizedConflictSide(maxBytes)) {
      out.push({ path: conflictPath, maxBytes });
    }
  }
  return out;
}

function formatMiB(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

/** Fail out of sync/pull before loading multi-10MB conflict sides into memory. */
export function refuseOversizedConflicts(
  label: string,
  oversized: readonly OversizedConflictPath[],
): never {
  const listed = oversized
    .slice(0, 8)
    .map((entry) => `${entry.path} (${formatMiB(entry.maxBytes)})`)
    .join(", ");
  const more = oversized.length > 8 ? ` (+${oversized.length - 8} more)` : "";
  throw new SodaError({
    sdMessage:
      `soda: sd ${label} cannot auto-resolve oversized conflicting path(s): ${listed}${more}. ` +
      `Materializing sides above ${formatMiB(MAX_CONFLICT_SIDE_BYTES)} hangs compare/merge.`,
    hint:
      "Pick one tip per path (checkout from HEAD or origin/<branch>), keep that content, then " +
      "'sd assign' + 'sd submit'. Or realign history (for example 'sd stream -c' after a compact " +
      "base) before syncing again. 'sd conflicts' only lists carry-merge records once they exist.",
  });
}
