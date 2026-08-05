import type { NormalizedVdiffRecord, VdiffFileRecord } from "../review/records.js";

export type FrameStyle =
  | "plain"
  | "header"
  | "border"
  | "muted"
  | "sidebar-title"
  | "sidebar"
  | "sidebar-selected"
  | "file-header"
  | "column-header"
  | "hunk"
  | "add"
  | "delete"
  | "context"
  | "status"
  | "separator";

export interface FrameSegment {
  text: string;
  style: FrameStyle;
}

export interface ReviewFrame {
  width: number;
  height: number;
  lines: string[];
  rows: FrameSegment[][];
}

export interface FrameSize {
  width: number;
  height: number;
  selectedFileIndex?: number;
  status?: string;
  sources?: Array<{ id: string; label: string }>;
}

interface DiffRow {
  kind: "context" | "change" | "hunk";
  oldNumber?: number;
  oldText?: string;
  newNumber?: number;
  newText?: string;
  hunk?: string;
}

export function sanitizeTerminalText(value: unknown): string {
  return [...String(value ?? "")]
    .filter((character) => {
      const code = character.codePointAt(0) ?? 0;
      const visible = code >= 32 && code !== 127 && code < 128 || code > 159;
      const unsafeFormat = code === 0x061c
        || code >= 0x200b && code <= 0x200f
        || code >= 0x202a && code <= 0x202e
        || code >= 0x2060 && code <= 0x2069
        || code === 0xfeff;
      return visible && !unsafeFormat;
    })
    .join("");
}

export function renderReviewFrame(
  records: readonly NormalizedVdiffRecord[],
  size: FrameSize,
): ReviewFrame {
  const width = Math.max(1, Math.floor(size.width));
  const height = Math.max(4, Math.floor(size.height));
  const files = records.filter((record): record is VdiffFileRecord => record.kind === "file");
  const selectedIndex = Math.max(0, Math.min(files.length - 1, size.selectedFileIndex ?? 0));
  const selected = files[selectedIndex];
  const sidebarWidth = width >= 80 ? Math.min(32, Math.max(22, Math.floor(width * 0.27))) : 0;
  const mainWidth = Math.max(1, width - (sidebarWidth ? sidebarWidth + 1 : 0));
  const rows: FrameSegment[][] = [];

  rows.push(headerRow(records, selectedIndex, files.length, width));
  rows.push([{ text: "─".repeat(width), style: "border" }]);

  const bodyHeight = height - 3;
  const mainRows = selected
    ? selectedFileRows(selected, mainWidth, bodyHeight)
    : emptyReviewRows(mainWidth, bodyHeight);
  const sidebarRows = sidebarWidth
    ? fileSidebarRows(files, selectedIndex, sidebarWidth, bodyHeight, size.sources ?? [])
    : [];

  for (let index = 0; index < bodyHeight; index += 1) {
    const main = mainRows[index] ?? [{ text: " ".repeat(mainWidth), style: "plain" as const }];
    if (!sidebarWidth) {
      rows.push(main);
      continue;
    }
    rows.push([
      ...(sidebarRows[index] ?? [{ text: " ".repeat(sidebarWidth), style: "sidebar" as const }]),
      { text: "│", style: "separator" },
      ...main,
    ]);
  }
  rows.push([{ text: fit(size.status || terminalHelp(), width), style: "status" }]);

  const normalizedRows = rows.slice(0, height).map((row) => fitSegments(row, width));
  return {
    width,
    height,
    rows: normalizedRows,
    lines: normalizedRows.map((row) => row.map((segment) => segment.text).join("")),
  };
}

export function renderReviewText(
  records: readonly NormalizedVdiffRecord[],
  sources: readonly { id: string; label: string }[] = [],
): string {
  const lines = ["sd tdiff"];
  for (const source of sources) {
    lines.push(`source ${sanitizeTerminalText(source.id)} ${sanitizeTerminalText(source.label)}`);
  }
  for (const record of records) {
    if (record.kind === "meta" && record.head) {
      lines.push(`head ${sanitizeTerminalText(record.head)}`);
    } else if (record.kind === "file") {
      lines.push("", `> ${actionBadge(record.action)} ${sanitizeTerminalText(record.path || "(unknown)")} [${sanitizeTerminalText(record.cl || "default")}]`);
      if (typeof record.diff === "string") {
        lines.push(...record.diff.split(/\r?\n/).map(sanitizeTerminalText));
      }
    } else if (record.kind === "merge") {
      lines.push("", `> conflict ${sanitizeTerminalText(record.path)} (${record.unresolved} unresolved)`);
    } else if (record.kind === "mergeChunk") {
      lines.push(`> ${sanitizeTerminalText(record.status)} ${sanitizeTerminalText(record.chunk)}`);
    }
  }
  return [...lines, "read-only non-interactive output"].join("\n") + "\n";
}

export function frameToText(frame: ReviewFrame): string {
  return frame.lines.join("\n").replace(/\s+$/, "") + "\n";
}

function headerRow(
  records: readonly NormalizedVdiffRecord[],
  selectedIndex: number,
  fileCount: number,
  width: number,
): FrameSegment[] {
  const meta = records.find((record) => record.kind === "meta");
  const head = meta && "head" in meta ? sanitizeTerminalText(meta.head) : "";
  const title = " SODA REVIEW ";
  const source = head ? `HEAD ${head.slice(0, 12)}` : "WORKTREE";
  const position = fileCount ? `FILE ${selectedIndex + 1}/${fileCount}` : "NO FILES";
  const text = `${title}  ${source}  ${position}`;
  return [{ text: fit(text, width), style: "header" }];
}

function fileSidebarRows(
  files: readonly VdiffFileRecord[],
  selectedIndex: number,
  width: number,
  height: number,
  sources: readonly { id: string; label: string }[],
): FrameSegment[][] {
  const rows: FrameSegment[][] = [
    [{ text: fit(` FILES (${files.length})`, width), style: "sidebar-title" }],
  ];
  if (sources.length) {
    rows.push([{ text: fit(` SOURCES (${sources.length})`, width), style: "sidebar-title" }]);
    for (const source of sources.slice(0, 3)) {
      rows.push([{ text: fit(`  ${sanitizeTerminalText(source.id)} ${sanitizeTerminalText(source.label)}`, width), style: "muted" }]);
    }
    rows.push([{ text: " ".repeat(width), style: "sidebar" }]);
  }
  const available = Math.max(0, height - rows.length);
  const start = selectedIndex >= available
    ? Math.max(0, selectedIndex - Math.floor(available / 2))
    : 0;
  for (let index = start; index < Math.min(files.length, start + available); index += 1) {
    const file = files[index];
    const selected = index === selectedIndex;
    const stats = fileStats(file);
    rows.push([{
      text: fit(`${selected ? ">" : " "} ${actionBadge(file.action)} ${sanitizeTerminalText(file.path || "(unknown)")}${stats ? ` ${stats}` : ""}`, width),
      style: selected ? "sidebar-selected" : "sidebar",
    }]);
  }
  while (rows.length < height) {
    rows.push([{ text: " ".repeat(width), style: "sidebar" }]);
  }
  return rows;
}

function selectedFileRows(file: VdiffFileRecord, width: number, height: number): FrameSegment[][] {
  const rows: FrameSegment[][] = [];
  const path = sanitizeTerminalText(file.path || file.newPath || file.oldPath || "(unknown)");
  const action = sanitizeTerminalText(file.action || "edit").toUpperCase();
  const stats = fileStats(file);
  rows.push([{ text: fit(` ${path}  ${action}${stats ? `  ${stats}` : ""}`, width), style: "file-header" }]);

  if (width >= 76) {
    rows.push(...splitDiffRows(file.diff, width, height - 1));
  } else {
    rows.push(...unifiedDiffRows(file.diff, width, height - 1));
  }
  while (rows.length < height) {
    rows.push([{ text: " ".repeat(width), style: "plain" }]);
  }
  return rows.slice(0, height);
}

function splitDiffRows(diff: unknown, width: number, maxRows: number): FrameSegment[][] {
  const gap = 1;
  const half = Math.max(8, Math.floor((width - gap) / 2));
  const rows: FrameSegment[][] = [[
    { text: fit(" ORIGINAL", half), style: "column-header" },
    { text: "│", style: "separator" },
    { text: fit(" MODIFIED", width - half - 1), style: "column-header" },
  ]];
  for (const row of parseUnifiedDiff(diff).slice(0, Math.max(0, maxRows - 1))) {
    if (row.kind === "hunk") {
      rows.push([{ text: fit(` ${row.hunk ?? ""}`, width), style: "hunk" }]);
      continue;
    }
    const left = formatSide(row.oldNumber, row.oldText, half);
    const right = formatSide(row.newNumber, row.newText, width - half - 1);
    rows.push([
      { text: left, style: row.kind === "change" && row.oldText !== undefined ? "delete" : "context" },
      { text: "│", style: "separator" },
      { text: right, style: row.kind === "change" && row.newText !== undefined ? "add" : "context" },
    ]);
  }
  return rows;
}

function unifiedDiffRows(diff: unknown, width: number, maxRows: number): FrameSegment[][] {
  const rows: FrameSegment[][] = [[{ text: fit(" CHANGES", width), style: "column-header" }]];
  for (const line of String(diff ?? "").split(/\r?\n/).slice(0, Math.max(0, maxRows - 1))) {
    const style: FrameStyle = line.startsWith("+")
      ? "add"
      : line.startsWith("-")
        ? "delete"
        : line.startsWith("@@")
          ? "hunk"
          : "context";
    rows.push([{ text: fit(` ${sanitizeTerminalText(line)}`, width), style }]);
  }
  return rows;
}

function parseUnifiedDiff(diff: unknown): DiffRow[] {
  const lines = String(diff ?? "").split(/\r?\n/);
  const rows: DiffRow[] = [];
  let oldNumber = 0;
  let newNumber = 0;
  for (let index = 0; index < lines.length;) {
    const line = lines[index];
    const hunk = line.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
    if (hunk) {
      oldNumber = Number.parseInt(hunk[1], 10);
      newNumber = Number.parseInt(hunk[2], 10);
      rows.push({ kind: "hunk", hunk: line });
      index += 1;
      continue;
    }
    if (line.startsWith("-") && !line.startsWith("---")) {
      const deleted: string[] = [];
      const added: string[] = [];
      while (index < lines.length && lines[index].startsWith("-") && !lines[index].startsWith("---")) {
        deleted.push(lines[index].slice(1));
        index += 1;
      }
      while (index < lines.length && lines[index].startsWith("+") && !lines[index].startsWith("+++")) {
        added.push(lines[index].slice(1));
        index += 1;
      }
      const count = Math.max(deleted.length, added.length);
      for (let offset = 0; offset < count; offset += 1) {
        rows.push({
          kind: "change",
          ...(deleted[offset] !== undefined ? { oldNumber: oldNumber++, oldText: deleted[offset] } : {}),
          ...(added[offset] !== undefined ? { newNumber: newNumber++, newText: added[offset] } : {}),
        });
      }
      continue;
    }
    if (line.startsWith("+") && !line.startsWith("+++")) {
      rows.push({ kind: "change", newNumber: newNumber++, newText: line.slice(1) });
    } else if (line.startsWith(" ")) {
      rows.push({
        kind: "context",
        oldNumber: oldNumber++,
        oldText: line.slice(1),
        newNumber: newNumber++,
        newText: line.slice(1),
      });
    }
    index += 1;
  }
  return rows;
}

function emptyReviewRows(width: number, height: number): FrameSegment[][] {
  const rows: FrameSegment[][] = [[{ text: fit(" No changed files", width), style: "muted" }]];
  while (rows.length < height) {
    rows.push([{ text: " ".repeat(width), style: "plain" as const }]);
  }
  return rows;
}

function formatSide(number: number | undefined, text: string | undefined, width: number): string {
  const numberText = number === undefined ? "    " : String(number).padStart(4);
  return fit(`${numberText} ${sanitizeTerminalText(text ?? "")}`, width);
}

function actionBadge(action: unknown): string {
  const value = String(action ?? "edit").toLowerCase();
  if (value === "add") {
    return "A";
  }
  if (value === "delete") {
    return "D";
  }
  if (value === "rename") {
    return "R";
  }
  return "M";
}

function fileStats(file: VdiffFileRecord): string {
  const additions = typeof file.additions === "number" ? file.additions : 0;
  const deletions = typeof file.deletions === "number" ? file.deletions : 0;
  return additions || deletions ? `+${additions} -${deletions}` : "";
}

function fit(value: string, width: number): string {
  const clean = sanitizeTerminalText(value);
  return clean.length >= width ? clean.slice(0, width) : clean.padEnd(width);
}

function fitSegments(segments: readonly FrameSegment[], width: number): FrameSegment[] {
  const output: FrameSegment[] = [];
  let remaining = width;
  for (const segment of segments) {
    if (remaining <= 0) {
      break;
    }
    const text = segment.text.slice(0, remaining);
    output.push({ ...segment, text });
    remaining -= text.length;
  }
  if (remaining > 0) {
    output.push({ text: " ".repeat(remaining), style: "plain" });
  }
  return output;
}

function terminalHelp(): string {
  return " j/k files   h sources   a assign   c chunk   r revert   s submit   o/x resolve   q quit ";
}
