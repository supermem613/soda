import { buildReviewFileIndex, createReviewFileIdentifier, getReviewFiles } from "../review/fileIndex.js";
import { formatReviewFileCompleteness } from "../review/fileNav.js";
import { buildReviewPathTree, flattenReviewPathTree } from "../review/fileTree.js";
import type { NormalizedVdiffRecord, VdiffFileRecord } from "../review/records.js";
import { isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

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
  | "column-header-focused"
  | "hunk"
  | "add"
  | "delete"
  | "context"
  | "status"
  | "separator"
  | "scroll-thumb"
  | "scroll-add"
  | "scroll-delete";

export interface FrameSegment {
  text: string;
  style: FrameStyle;
  target?: FrameTarget;
}

export type PaneFocus = "files" | "original" | "modified";
export type FrameTarget =
  | { kind: "file"; index: number }
  | { kind: "pane"; pane: PaneFocus };

export interface ReviewFrame {
  width: number;
  height: number;
  lines: string[];
  rows: FrameSegment[][];
  scrollOffset: number;
  maxScroll: number;
}

export interface ReviewThreadMarker {
  taskId?: string;
  status?: string;
  queue?: string;
  body?: string;
  messages?: ReadonlyArray<{ role?: string; body?: string }>;
  anchor?: { file?: string; line?: number };
}

export interface ReviewThreadOverlay {
  open: boolean;
  file?: string;
  line?: number;
  selectedTaskId?: string;
  composer?: string;
  threads?: readonly ReviewThreadMarker[];
}

export interface FrameSize {
  width: number;
  height: number;
  selectedFileIndex?: number;
  selectedFileId?: string | null;
  status?: string;
  sources?: Array<{ id: string; label: string }>;
  scrollOffset?: number;
  focus?: PaneFocus;
  threads?: readonly ReviewThreadMarker[];
  overlay?: ReviewThreadOverlay;
}

interface DiffRow {
  kind: "context" | "change" | "hunk";
  oldNumber?: number;
  oldText?: string;
  newNumber?: number;
  newText?: string;
  hunk?: string;
}

export function sanitizeTerminalText<TUnparsed>(value: TUnparsed): string {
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
  const files = /* SAFETY: asserted as VdiffFileRecord[]. */ getReviewFiles(records) as VdiffFileRecord[];
  let selectedIndex = Math.max(0, Math.min(files.length - 1, size.selectedFileIndex ?? 0));
  if (size.selectedFileId) {
    const byId = files.findIndex((file) => createReviewFileIdentifier(file) === size.selectedFileId);
    if (byId >= 0) {
      selectedIndex = byId;
    }
  }
  const selected = files[selectedIndex];
  const focus = size.focus ?? "files";
  const sidebarWidth = width >= 80 ? Math.min(32, Math.max(22, Math.floor(width * 0.27))) : 0;
  const mainWidth = Math.max(1, width - (sidebarWidth ? sidebarWidth + 1 : 0));
  const rows: FrameSegment[][] = [];

  rows.push(headerRow(records, selectedIndex, files.length, width));
  rows.push([{ text: "─".repeat(width), style: "border" }]);

  const overlayHeight = size.overlay?.open ? 6 : 0;
  const bodyHeight = height - 3 - overlayHeight;
  const selectedPane = selected
    ? selectedFileRows(selected, mainWidth, bodyHeight, size.scrollOffset ?? 0, focus, size.threads)
    : { rows: emptyReviewRows(mainWidth, bodyHeight), scrollOffset: 0, maxScroll: 0 };
  const sidebarRows = sidebarWidth
    ? fileSidebarRows(files, selectedIndex, sidebarWidth, bodyHeight, size.sources ?? [], focus)
    : [];

  for (let index = 0; index < bodyHeight; index += 1) {
    const main = selectedPane.rows[index] ?? [{ text: " ".repeat(mainWidth), style: "plain" as const }];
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
  if (size.overlay?.open) {
    rows.push(...threadOverlayRows(size.overlay, width));
  }
  rows.push([{ text: fit(size.status || terminalHelp(), width), style: "status" }]);

  const normalizedRows = rows.slice(0, height).map((row) => fitSegments(row, width));
  return {
    width,
    height,
    rows: normalizedRows,
    lines: normalizedRows.map((row) => row.map((segment) => segment.text).join("")),
    scrollOffset: selectedPane.scrollOffset,
    maxScroll: selectedPane.maxScroll,
  };
}

export function hitTestReviewFrame(
  frame: ReviewFrame,
  x: number,
  y: number,
): FrameTarget | undefined {
  const row = frame.rows[y - 1];
  if (!row || x < 1) {
    return undefined;
  }
  let column = 1;
  for (const segment of row) {
    const end = column + segment.text.length;
    if (x >= column && x < end) {
      return segment.target;
    }
    column = end;
  }
  return undefined;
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
      if (isRuntimeString(record.diff)) {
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
  const position = formatReviewFileCompleteness(selectedIndex + 1, fileCount, "short");
  const text = `${title}  ${source}  ${position}`;
  return [{ text: fit(text, width), style: "header" }];
}

function fileSidebarRows(
  files: readonly VdiffFileRecord[],
  selectedIndex: number,
  width: number,
  height: number,
  sources: readonly { id: string; label: string }[],
  focus: PaneFocus,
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
  const indexEntries = buildReviewFileIndex(files).files;
  const flat = flattenReviewPathTree(buildReviewPathTree(indexEntries), { expandAll: true });
  const idToFileIndex = new Map<string, number>();
  for (let fileIndex = 0; fileIndex < files.length; fileIndex += 1) {
    idToFileIndex.set(createReviewFileIdentifier(files[fileIndex]!), fileIndex);
  }
  let selectedFlat = 0;
  for (let flatIndex = 0; flatIndex < flat.length; flatIndex += 1) {
    const row = flat[flatIndex]!;
    if (row.kind === "file" && idToFileIndex.get(row.entry.id) === selectedIndex) {
      selectedFlat = flatIndex;
      break;
    }
  }
  const available = Math.max(0, height - rows.length);
  const start = selectedFlat >= available
    ? Math.max(0, selectedFlat - Math.floor(available / 2))
    : 0;
  for (let flatIndex = start; flatIndex < Math.min(flat.length, start + available); flatIndex += 1) {
    const row = flat[flatIndex]!;
    const indent = " ".repeat(Math.min(6, row.depth));
    if (row.kind === "dir") {
      const stats = row.additions || row.deletions
        ? ` +${row.additions}/-${row.deletions}`
        : "";
      rows.push([{
        text: fit(`  ${indent}${sanitizeTerminalText(row.name)}/${stats}`, width),
        style: "muted",
      }]);
      continue;
    }
    const fileIndex = idToFileIndex.get(row.entry.id) ?? -1;
    const selected = fileIndex === selectedIndex;
    const stats = row.additions || row.deletions ? ` +${row.additions}/-${row.deletions}` : "";
    const cl = row.entry.cl && row.entry.cl !== "default" ? ` [${sanitizeTerminalText(row.entry.cl)}]` : "";
    rows.push([{
      text: fit(`${selected ? ">" : " "} ${indent}${actionBadge(row.entry.action)} ${sanitizeTerminalText(row.name)}${cl}${stats}`, width),
      style: selected && focus === "files" ? "sidebar-selected" : "sidebar",
      target: fileIndex >= 0 ? { kind: "file", index: fileIndex } : undefined,
    }]);
  }
  while (rows.length < height) {
    rows.push([{ text: " ".repeat(width), style: "sidebar" }]);
  }
  return rows;
}

type SelectedFileRowsResultContract = { rows: FrameSegment[][]; scrollOffset: number; maxScroll: number };
function selectedFileRows(
  file: VdiffFileRecord,
  width: number,
  height: number,
  requestedOffset: number,
  focus: PaneFocus,
  threads?: readonly ReviewThreadMarker[],
): SelectedFileRowsResultContract {
  const rows: FrameSegment[][] = [];
  const path = sanitizeTerminalText(file.path || file.newPath || file.oldPath || "(unknown)");
  const action = sanitizeTerminalText(file.action || "edit").toUpperCase();
  const stats = fileStats(file);
  rows.push([{ text: fit(` ${path}  ${action}${stats ? `  ${stats}` : ""}`, width), style: "file-header" }]);

  const overviewWidth = width >= 40 ? 2 : 0;
  const contentWidth = width - overviewWidth;
  const filePath = file.path || file.newPath || file.oldPath || "";
  const renderedDiffRows = width >= 76
    ? splitDiffRows(file.diff, contentWidth, focus, filePath, threads)
    : unifiedDiffRows(file.diff, contentWidth, focus, filePath, threads);
  const columnHeader = renderedDiffRows[0] ?? [{ text: " ".repeat(contentWidth), style: "column-header" as const }];
  const allDiffRows = renderedDiffRows.slice(1);
  const visibleCount = Math.max(0, height - 2);
  const maxScroll = Math.max(0, allDiffRows.length - visibleCount);
  const scrollOffset = Math.max(0, Math.min(maxScroll, Math.floor(requestedOffset)));
  const visibleDiffRows = allDiffRows.slice(scrollOffset, scrollOffset + visibleCount);
  const overview = overviewWidth
    ? overviewRows(allDiffRows, visibleCount, scrollOffset)
    : [];
  rows.push([
    ...columnHeader,
    ...(overviewWidth ? [{ text: "  ", style: "column-header" as const }] : []),
  ]);
  for (let index = 0; index < visibleCount; index += 1) {
    const content = visibleDiffRows[index] ?? [{ text: " ".repeat(contentWidth), style: "plain" as const }];
    rows.push([
      ...content,
      ...(overviewWidth ? overview[index] : []),
    ]);
  }
  while (rows.length < height) {
    rows.push([{ text: " ".repeat(width), style: "plain" }]);
  }
  return { rows: rows.slice(0, height), scrollOffset, maxScroll };
}

function splitDiffRows<TUnparsed>(
  diff: TUnparsed,
  width: number,
  focus: PaneFocus,
  filePath = "",
  threads?: readonly ReviewThreadMarker[],
): FrameSegment[][] {
  const gap = 1;
  const half = Math.max(8, Math.floor((width - gap) / 2));
  const rows: FrameSegment[][] = [[
    {
      text: fit(" ORIGINAL", half),
      style: focus === "original" ? "column-header-focused" : "column-header",
      target: { kind: "pane", pane: "original" },
    },
    { text: "│", style: "separator" },
    {
      text: fit(" MODIFIED", width - half - 1),
      style: focus === "modified" ? "column-header-focused" : "column-header",
      target: { kind: "pane", pane: "modified" },
    },
  ]];
  for (const row of parseUnifiedDiff(diff)) {
    if (row.kind === "hunk") {
      rows.push([{ text: fit(` ${row.hunk ?? ""}`, width), style: "hunk" }]);
      continue;
    }
    const left = formatSide(row.oldNumber, row.oldText, half, filePath, threads);
    const right = formatSide(row.newNumber, row.newText, width - half - 1, filePath, threads);
    rows.push([
      {
        text: left,
        style: row.kind === "change" && row.oldText !== undefined ? "delete" : "context",
        target: { kind: "pane", pane: "original" },
      },
      { text: "│", style: "separator" },
      {
        text: right,
        style: row.kind === "change" && row.newText !== undefined ? "add" : "context",
        target: { kind: "pane", pane: "modified" },
      },
    ]);
  }
  return rows;
}

function unifiedDiffRows<TUnparsed>(
  diff: TUnparsed,
  width: number,
  focus: PaneFocus,
  filePath = "",
  threads?: readonly ReviewThreadMarker[],
): FrameSegment[][] {
  const target = { kind: "pane" as const, pane: "modified" as const };
  const rows: FrameSegment[][] = [[{
    text: fit(" CHANGES", width),
    style: focus === "modified" ? "column-header-focused" : "column-header",
    target,
  }]];
  let oldNumber = 0;
  let newNumber = 0;
  for (const line of String(diff ?? "").split(/\r?\n/)) {
    const style: FrameStyle = line.startsWith("+")
      ? "add"
      : line.startsWith("-")
        ? "delete"
        : line.startsWith("@@")
          ? "hunk"
          : "context";
    const hunk = line.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
    let lineNo: number | undefined;
    if (hunk) {
      oldNumber = Number.parseInt(hunk[1], 10);
      newNumber = Number.parseInt(hunk[2], 10);
    } else if (line.startsWith("+") && !line.startsWith("+++")) {
      lineNo = newNumber;
      newNumber += 1;
    } else if (line.startsWith("-") && !line.startsWith("---")) {
      lineNo = oldNumber;
      oldNumber += 1;
    } else if (line.startsWith(" ")) {
      lineNo = newNumber;
      oldNumber += 1;
      newNumber += 1;
    }
    const mark = threads ? threadMark(threads, filePath, lineNo) : " ";
    rows.push([{ text: fit(`${mark}${sanitizeTerminalText(line)}`, width), style, target }]);
  }
  return rows;
}

function overviewRows(
  diffRows: readonly FrameSegment[][],
  visibleCount: number,
  scrollOffset: number,
): FrameSegment[][] {
  if (visibleCount <= 0) {
    return [];
  }
  const total = Math.max(1, diffRows.length);
  const marks = Array.from({ length: visibleCount }, () => ({ add: false, delete: false }));
  for (const [index, row] of diffRows.entries()) {
    const slot = Math.min(visibleCount - 1, Math.floor(index * visibleCount / total));
    marks[slot].add ||= row.some((segment) => segment.style === "add");
    marks[slot].delete ||= row.some((segment) => segment.style === "delete");
  }
  const thumbStart = Math.min(
    visibleCount - 1,
    Math.floor(scrollOffset * visibleCount / total),
  );
  const thumbEnd = Math.max(
    thumbStart,
    Math.min(
      visibleCount - 1,
      Math.ceil((scrollOffset + visibleCount) * visibleCount / total) - 1,
    ),
  );
  return marks.map((mark, slot) => {
    const thumb = slot >= thumbStart && slot <= thumbEnd;
    return [
      {
        text: mark.delete ? "▌" : thumb ? "█" : "│",
        style: mark.delete ? "scroll-delete" : thumb ? "scroll-thumb" : "muted",
      },
      {
        text: mark.add ? "▐" : thumb ? "█" : "│",
        style: mark.add ? "scroll-add" : thumb ? "scroll-thumb" : "muted",
      },
    ];
  });
}

function parseUnifiedDiff<TUnparsed>(diff: TUnparsed): DiffRow[] {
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
        type RowValueContract = {
          kind: "change";
          oldNumber?: number;
          oldText?: string;
          newNumber?: number;
          newText?: string;
        };
const row: RowValueContract = { kind: "change" };
        if (deleted[offset] !== undefined) {
          row.oldNumber = oldNumber++;
          row.oldText = deleted[offset];
        }
        if (added[offset] !== undefined) {
          row.newNumber = newNumber++;
          row.newText = added[offset];
        }
        rows.push(row);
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

function threadOverlayRows(overlay: ReviewThreadOverlay, width: number): FrameSegment[][] {
  const file = sanitizeTerminalText(overlay.file ?? "");
  const line = overlay.line !== undefined ? String(overlay.line) : "?";
  const selected = overlay.threads?.find((thread) => thread.taskId === overlay.selectedTaskId)
    ?? overlay.threads?.[0];
  const preview = sanitizeTerminalText(selected?.body ?? selected?.messages?.[0]?.body ?? "(empty)");
  const composer = sanitizeTerminalText(overlay.composer ?? "");
  return [
    [{ text: "─".repeat(width), style: "border" }],
    [{ text: fit(` THREADS ${file}:${line}`, width), style: "sidebar-title" }],
    [{ text: fit(` > ${sanitizeTerminalText(selected?.taskId ?? "-")} ${sanitizeTerminalText(selected?.status ?? "")} ${preview}`, width), style: "sidebar-selected" }],
    [{ text: fit(` composer ${composer}`, width), style: "status" }],
    [{ text: fit(" n compose   m reply   y resolve   d abandon   t close", width), style: "muted" }],
    [{ text: " ".repeat(width), style: "plain" }],
  ];
}

function threadMark(
  threads: readonly ReviewThreadMarker[] | undefined,
  filePath: string,
  line?: number,
): string {
  if (!threads?.length || line === undefined || !filePath) {
    return " ";
  }
  let count = 0;
  for (const thread of threads) {
    if (thread.anchor?.file === filePath && thread.anchor.line === line) {
      count += 1;
    }
  }
  if (count <= 0) {
    return " ";
  }
  if (count === 1) {
    return "*";
  }
  if (count < 10) {
    return String(count);
  }
  return "+";
}

function formatSide(
  number: number | undefined,
  text: string | undefined,
  width: number,
  filePath = "",
  threads?: readonly ReviewThreadMarker[],
): string {
  const numberText = number === undefined ? "    " : String(number).padStart(4);
  const mark = threads ? threadMark(threads, filePath, number) : "";
  return fit(`${mark}${numberText} ${sanitizeTerminalText(text ?? "")}`, width);
}

function actionBadge<TUnparsed>(action: TUnparsed): string {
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
  const additions = isRuntimeNumber(file.additions) ? file.additions : 0;
  const deletions = isRuntimeNumber(file.deletions) ? file.deletions : 0;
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
  return " Tab panes   arrows move   mouse select/scroll   PgUp/PgDn page   h sources   a/c edit   r/s action   q quit ";
}
