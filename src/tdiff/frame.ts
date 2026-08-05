import type { NormalizedVdiffRecord } from "../review/records.js";

export interface ReviewFrame {
  width: number;
  height: number;
  lines: string[];
}

export interface FrameSize {
  width: number;
  height: number;
  selectedFileIndex?: number;
  status?: string;
  sources?: Array<{ id: string; label: string }>;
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
  const height = Math.max(1, Math.floor(size.height));
  const lines = reviewLines(records, size.selectedFileIndex);
  if (size.sources?.length) {
    lines.splice(1, 0, ...size.sources.map((source) =>
      `source ${sanitizeTerminalText(source.id)} ${sanitizeTerminalText(source.label)}`
    ));
  }
  const footer = sanitizeTerminalText(size.status || terminalHelp());
  const bodyRows = Math.max(0, height - 2);
  const body = lines.slice(1);
  const selectedLine = body.findIndex((line) => line.startsWith("> "));
  const bodyStart = selectedLine >= bodyRows && bodyRows > 0
    ? Math.max(0, selectedLine - Math.floor(bodyRows / 2))
    : 0;
  const visible = [
    lines[0],
    ...body.slice(bodyStart, bodyStart + bodyRows),
  ].slice(0, Math.max(0, height - 1)).map((line) => line.slice(0, width));
  while (visible.length < height) {
    visible.push("");
  }
  visible[height - 1] = footer.slice(0, width);
  return { width, height, lines: visible };
}

export function renderReviewText(
  records: readonly NormalizedVdiffRecord[],
  sources: readonly { id: string; label: string }[] = [],
): string {
  const lines = reviewLines(records, 0);
  if (sources.length) {
    lines.splice(1, 0, ...sources.map((source) =>
      `source ${sanitizeTerminalText(source.id)} ${sanitizeTerminalText(source.label)}`
    ));
  }
  return [...lines, "read-only non-interactive output"].join("\n") + "\n";
}

function reviewLines(records: readonly NormalizedVdiffRecord[], selectedFileIndex = 0): string[] {
  const lines = ["sd tdiff"];
  let selectableIndex = 0;

  for (const record of records) {
    if (record.kind === "meta") {
      const head = sanitizeTerminalText(record.head);
      if (head) {
        lines.push(`head ${head}`);
      }
      continue;
    }
    if (record.kind === "file") {
      const path = sanitizeTerminalText(record.path || record.newPath || record.oldPath || "(unknown)");
      const action = sanitizeTerminalText(record.action || "edit");
      const cl = sanitizeTerminalText(record.cl || "default");
      const marker = selectableIndex === selectedFileIndex ? ">" : " ";
      lines.push("", `${marker} ${action} ${path} [${cl}]`);
      selectableIndex += 1;
      if (typeof record.diff === "string") {
        lines.push(...record.diff.split(/\r?\n/).map(sanitizeTerminalText));
      }
      continue;
    }
    if (record.kind === "merge") {
      const marker = selectableIndex === selectedFileIndex ? ">" : " ";
      lines.push("", `${marker} conflict ${sanitizeTerminalText(record.path)} (${record.unresolved} unresolved)`);
      selectableIndex += 1;
      continue;
    }
    if (record.kind === "mergeChunk") {
      const marker = selectableIndex === selectedFileIndex ? ">" : " ";
      lines.push(`${marker} ${sanitizeTerminalText(record.status)} ${sanitizeTerminalText(record.chunk)}`);
      selectableIndex += 1;
    }
  }

  return lines;
}

export function frameToText(frame: ReviewFrame): string {
  const lines = [...frame.lines];
  const footer = lines.pop() ?? "";
  while (lines.at(-1) === "") {
    lines.pop();
  }
  if (footer) {
    lines.push(footer);
  }
  return lines.join("\n").replace(/\s+$/, "") + "\n";
}

function terminalHelp(): string {
  return "j/k navigate  h source  a assign  c chunk  r revert  R revert CL  s submit  o/x resolve  q exit";
}
