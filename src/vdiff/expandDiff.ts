import type { VdiffRecord } from "../review/records.js";
import { diffTokens } from "../diff/myers.js";
import { isRuntimeString } from "../domain/runtime-type.js";

function splitContentLines(text: string): string[] {
  const lines = String(text == null ? "" : text).split(/\r?\n/);
  if (lines.length && lines[lines.length - 1] === "") {
    lines.pop();
  }
  return lines;
}

/**
 * A unified diff that keeps EVERY line of the file as context, so the viewer can
 * always reach the head and tail of a file instead of only the git default
 * three lines around each hunk. The single hunk header spans the whole file:
 * `@@ -1,<old> +1,<new> @@`.
 *
 * This is the authoritative full-context diff. It runs on the shared
 * linear-space engine, so memory is linear and no size gate is needed. Cost is
 * driven by edit distance rather than file size, so the expensive shape is a
 * file whose lines were reordered wholesale: nothing is one-sided, nothing can
 * be reduced away, and 40,000 such lines take about 11 s. A cell-count gate
 * cannot express that, since it would also reject a large file with scattered
 * edits, which is the case that reduces to nearly free. The viewer keeps a
 * bounded fallback of its own for records that reach the page without a diff,
 * but that fallback is an approximation and this result wins wherever both
 * exist.
 */
export function fullContextUnifiedDiff(oldText: string, newText: string): string {
  const oldLines = splitContentLines(oldText);
  const newLines = splitContentLines(newText);
  if (oldLines.length === 0 && newLines.length === 0) {
    return "";
  }
  const out: string[] = [`@@ -1,${oldLines.length} +1,${newLines.length} @@`];
  let i = 0;
  let j = 0;
  for (const op of diffTokens(oldLines, newLines)) {
    if (op === "=") {
      out.push(" " + newLines[j]);
      i += 1;
      j += 1;
    } else if (op === "-") {
      out.push("-" + oldLines[i]);
      i += 1;
    } else {
      out.push("+" + newLines[j]);
      j += 1;
    }
  }
  return out.join("\n");
}

/**
 * Re-inflate a clipped git unified diff to FULL file context in O(file length),
 * by filling the unchanged runs git omitted from the full new content. This
 * reuses git's already-computed change set instead of recomputing an LCS, so it
 * has no size cap and stays correct for chunk-scoped diffs (the diff and the new
 * content come from the same materialized blob). The new content alone is enough
 * because every line outside a hunk is unchanged. Returns the diff untouched if
 * it has no hunk header.
 */
function parseUnifiedHunkHeader(raw: string): { oldStart: number; oldCount: number; newStart: number; newCount: number } | null {
  const match = raw.match(/^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/);
  if (!match) {
    return null;
  }
  return {
    oldStart: parseInt(match[1], 10),
    oldCount: parseInt(match[2] ?? "1", 10),
    newStart: parseInt(match[3], 10),
    newCount: parseInt(match[4] ?? "1", 10),
  };
}

export function inflateUnifiedDiffToFullContext(diff: string, newText: string): string {
  const newLines = splitContentLines(newText);
  const body: string[] = [];
  let newContentIndex = 0;
  let oldLine = 1;
  let newLine = 1;
  let added = 0;
  let deleted = 0;
  let sawHunk = false;
  for (const raw of diff.split(/\r?\n/)) {
    const header = parseUnifiedHunkHeader(raw);
    if (header) {
      const oldGap = header.oldStart - oldLine;
      const newGap = header.newStart - newLine;
      if (oldGap < 0 || newGap < 0 || oldGap !== newGap) {
        return diff;
      }
      while (newContentIndex < header.newStart - 1 && newContentIndex < newLines.length) {
        body.push(" " + newLines[newContentIndex]);
        newContentIndex++;
      }
      sawHunk = true;
      oldLine = header.oldStart + header.oldCount;
      newLine = header.newStart + header.newCount;
      newContentIndex = header.newStart + header.newCount - 1;
      continue;
    }
    if (!sawHunk || raw.charAt(0) === "\\") {
      // Pre-hunk preamble or a "\\ No newline at end of file" marker: no line.
      continue;
    }
    const marker = raw.charAt(0);
    if (marker === "+") {
      body.push(raw);
      added++;
    } else if (marker === "-") {
      body.push(raw);
      deleted++;
    } else if (marker === " ") {
      body.push(raw);
    }
  }
  if (!sawHunk) {
    return diff;
  }
  while (newContentIndex < newLines.length) {
    body.push(" " + newLines[newContentIndex]);
    newContentIndex++;
  }
  const newLen = newLines.length;
  const oldLen = newLen - added + deleted;
  return `@@ -1,${Math.max(oldLen, 1)} +1,${Math.max(newLen, 1)} @@\n` + body.join("\n");
}
function expandFileRecord(record: VdiffRecord): VdiffRecord {
  const newContent = record.newContent;
  const diff = record.diff;
  // Primary path: re-inflate git's own diff to full context using the full new
  // content. O(file length), so it works at any size. Only an edit reaches here
  // with both a diff and new content; an add or delete already emits every line.
  if (isRuntimeString(diff) && diff !== "" && isRuntimeString(newContent)) {
    return { ...record, diff: inflateUnifiedDiffToFullContext(diff, newContent) };
  }
  // Fallback: no usable git diff but both sides are present (captured input).
  // The full-context LCS is linear-space now, so there is no size gate here and
  // no record is handed to the viewer without a diff because it was too large.
  const oldContent = record.oldContent;
  if (isRuntimeString(oldContent) && isRuntimeString(newContent)) {
    return { ...record, diff: fullContextUnifiedDiff(oldContent, newContent) };
  }
  return record;
}

/**
 * Rewrite every edited text file record so its `diff` carries full file context.
 * Applied at the client-facing boundary (static export and the per-file fetch) so
 * the viewer renders the complete file with unchanged runs collapsed, never a
 * file clipped to the change neighborhood. Input records are not mutated.
 */
export function expandVdiffRecords(records: VdiffRecord[]): VdiffRecord[] {
  return records.map((record) => (record.kind === "file" ? expandFileRecord(record) : record));
}
