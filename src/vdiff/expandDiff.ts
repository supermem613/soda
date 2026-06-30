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

function expandFileRecord(record: VdiffRecord): VdiffRecord {
  // Only true edits carry the truncation problem. An add diffs against the empty
  // file and a delete against the empty file, so git already emits every line.
  const oldContent = record.oldContent;
  const newContent = record.newContent;
  if (typeof oldContent !== "string" || typeof newContent !== "string") {
    return record;
  }
  const oldCount = splitContentLines(oldContent).length;
  const newCount = splitContentLines(newContent).length;
  if (oldCount * newCount > FULL_CONTEXT_CELL_CAP) {
    return record;
  }
  return { ...record, diff: fullContextUnifiedDiff(oldContent, newContent) };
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
