import type { VdiffRecord } from "./html.js";

// LCS full-context diff is O(oldLines * newLines) in time and memory. Above this
// product we keep the engine's truncated git diff rather than risk a multi-second
// stall or a huge matrix on a pathologically large edited file. The vast majority
// of source files are far under this bound.
export const FULL_CONTEXT_CELL_CAP = 4_000_000;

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
 * three lines around each hunk. Mirrors the client buildFullContextDiff LCS so a
 * server-expanded diff and a client-derived one agree. The single hunk header
 * spans the whole file: `@@ -1,<old> +1,<new> @@`.
 */
export function fullContextUnifiedDiff(oldText: string, newText: string): string {
  const oldLines = splitContentLines(oldText);
  const newLines = splitContentLines(newText);
  if (oldLines.length === 0 && newLines.length === 0) {
    return "";
  }
  const memo: number[][] = Array.from({ length: oldLines.length + 1 }, () => new Array<number>(newLines.length + 1).fill(0));
  for (let i = oldLines.length - 1; i >= 0; i--) {
    for (let j = newLines.length - 1; j >= 0; j--) {
      memo[i][j] = oldLines[i] === newLines[j] ? memo[i + 1][j + 1] + 1 : Math.max(memo[i + 1][j], memo[i][j + 1]);
    }
  }
  const out: string[] = [`@@ -1,${oldLines.length} +1,${newLines.length} @@`];
  let i = 0;
  let j = 0;
  while (i < oldLines.length || j < newLines.length) {
    if (i < oldLines.length && j < newLines.length && oldLines[i] === newLines[j]) {
      out.push(" " + newLines[j]);
      i++;
      j++;
    } else if (j < newLines.length && (i === oldLines.length || memo[i][j + 1] >= memo[i + 1][j])) {
      out.push("+" + newLines[j]);
      j++;
    } else if (i < oldLines.length) {
      out.push("-" + oldLines[i]);
      i++;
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
  if (typeof diff === "string" && diff !== "" && typeof newContent === "string") {
    return { ...record, diff: inflateUnifiedDiffToFullContext(diff, newContent) };
  }
  // Fallback: no usable git diff but both sides are present (captured input).
  // LCS full context, capped because it is O(old * new).
  const oldContent = record.oldContent;
  if (typeof oldContent === "string" && typeof newContent === "string") {
    const oldCount = splitContentLines(oldContent).length;
    const newCount = splitContentLines(newContent).length;
    if (oldCount * newCount <= FULL_CONTEXT_CELL_CAP) {
      return { ...record, diff: fullContextUnifiedDiff(oldContent, newContent) };
    }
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
