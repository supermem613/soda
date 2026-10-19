import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  ReviewController,
  applyVdiffSourceMeta,
  assertHistoryDepthAliasOnly,
  assertReviewSourceSelector,
  buildReviewPathTree,
  createReviewFsWatch,
  createVdiffProviderOperations,
  createVdiffProviders,
  flattenReviewPathTree,
  formatReviewFileCompleteness,
  handleVdiffAction,
  isReviewHistoryAlias,
  normalizeVdiffRecords,
  readDiffFile,
  readDiffJson,
  readStdin,
  resolveReviewHistoryDepth,
  resolveReviewSource,
  resultSetToRecords,
  tryBindReviewSession,
  tryDisposeBoundReviewSession,
  tryRefreshReviewSessionStructure
} from "./chunk-UY7U5I5F.js";
import "./chunk-EUUHL6ZT.js";
import "./chunk-FNPWLETH.js";
import "./chunk-G4T32X7H.js";
import "./chunk-KAL75NID.js";
import "./chunk-7DWCKXNQ.js";
import "./chunk-DFFV43ST.js";
import "./chunk-PRZARC2A.js";
import {
  buildDpkDiffResultSet
} from "./chunk-D3WOKZV2.js";
import "./chunk-WS73DXWQ.js";
import "./chunk-QCC7B5UR.js";
import {
  abandonReviewTask,
  ackReviewNavigateCommand,
  buildReviewFileIndex,
  createReviewFileIdentifier,
  getReviewFiles,
  listReviewTasks,
  normalizeReviewTaskAnchor,
  postReviewTask,
  readPendingReviewNavigate,
  resolveReviewTask
} from "./chunk-C2G2QTAW.js";
import "./chunk-VM3VG2GU.js";
import "./chunk-KEWHBILB.js";
import "./chunk-GYBH2HJU.js";
import "./chunk-PGKDNGCN.js";
import "./chunk-S4HSREWN.js";
import "./chunk-RU7DOJJ5.js";
import "./chunk-OJDWYB2N.js";
import "./chunk-XDN6JO7E.js";
import {
  invocationWorkingDir,
  resolveFilesystemArtifactPath
} from "./chunk-ANZCHQB5.js";
import "./chunk-AYY57MDC.js";
import "./chunk-CIQZB5VU.js";
import "./chunk-XKYPAPXZ.js";
import "./chunk-M3UCV6DB.js";
import "./chunk-B5K2X74M.js";
import "./chunk-LALMPOE7.js";
import {
  runTextReadCommand
} from "./chunk-IPXSZ7BA.js";
import "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import {
  findRepoRoot,
  isWorkspaceInitialized
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import {
  formatErrorJson
} from "./chunk-RV4J47W2.js";
import {
  isRuntimeNumber,
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/tdiff.ts
import path from "node:path";

// src/tdiff/frame.ts
function sanitizeTerminalText(value) {
  return [...String(value ?? "")].filter((character) => {
    const code = character.codePointAt(0) ?? 0;
    const visible = code >= 32 && code !== 127 && code < 128 || code > 159;
    const unsafeFormat = code === 1564 || code >= 8203 && code <= 8207 || code >= 8234 && code <= 8238 || code >= 8288 && code <= 8297 || code === 65279;
    return visible && !unsafeFormat;
  }).join("");
}
function renderReviewFrame(records, size) {
  const width = Math.max(1, Math.floor(size.width));
  const height = Math.max(4, Math.floor(size.height));
  const files = (
    /* SAFETY: asserted as VdiffFileRecord[]. */
    getReviewFiles(records)
  );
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
  const rows = [];
  rows.push(headerRow(records, selectedIndex, files.length, width));
  rows.push([{ text: "\u2500".repeat(width), style: "border" }]);
  const overlayHeight = size.overlay?.open ? 6 : 0;
  const bodyHeight = height - 3 - overlayHeight;
  const selectedPane = selected ? selectedFileRows(selected, mainWidth, bodyHeight, size.scrollOffset ?? 0, focus, size.threads) : { rows: emptyReviewRows(mainWidth, bodyHeight), scrollOffset: 0, maxScroll: 0 };
  const sidebarRows = sidebarWidth ? fileSidebarRows(files, selectedIndex, sidebarWidth, bodyHeight, size.sources ?? [], focus) : [];
  for (let index = 0; index < bodyHeight; index += 1) {
    const main = selectedPane.rows[index] ?? [{ text: " ".repeat(mainWidth), style: "plain" }];
    if (!sidebarWidth) {
      rows.push(main);
      continue;
    }
    rows.push([
      ...sidebarRows[index] ?? [{ text: " ".repeat(sidebarWidth), style: "sidebar" }],
      { text: "\u2502", style: "separator" },
      ...main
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
    maxScroll: selectedPane.maxScroll
  };
}
function hitTestReviewFrame(frame, x, y) {
  const row = frame.rows[y - 1];
  if (!row || x < 1) {
    return void 0;
  }
  let column = 1;
  for (const segment of row) {
    const end = column + segment.text.length;
    if (x >= column && x < end) {
      return segment.target;
    }
    column = end;
  }
  return void 0;
}
function renderReviewText(records, sources = []) {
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
function headerRow(records, selectedIndex, fileCount, width) {
  const meta = records.find((record) => record.kind === "meta");
  const head = meta && "head" in meta ? sanitizeTerminalText(meta.head) : "";
  const title = " SODA REVIEW ";
  const source = head ? `HEAD ${head.slice(0, 12)}` : "WORKTREE";
  const position = formatReviewFileCompleteness(selectedIndex + 1, fileCount, "short");
  const text = `${title}  ${source}  ${position}`;
  return [{ text: fit(text, width), style: "header" }];
}
function fileSidebarRows(files, selectedIndex, width, height, sources, focus) {
  const rows = [
    [{ text: fit(` FILES (${files.length})`, width), style: "sidebar-title" }]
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
  const idToFileIndex = /* @__PURE__ */ new Map();
  for (let fileIndex = 0; fileIndex < files.length; fileIndex += 1) {
    idToFileIndex.set(createReviewFileIdentifier(files[fileIndex]), fileIndex);
  }
  let selectedFlat = 0;
  for (let flatIndex = 0; flatIndex < flat.length; flatIndex += 1) {
    const row = flat[flatIndex];
    if (row.kind === "file" && idToFileIndex.get(row.entry.id) === selectedIndex) {
      selectedFlat = flatIndex;
      break;
    }
  }
  const available = Math.max(0, height - rows.length);
  const start = selectedFlat >= available ? Math.max(0, selectedFlat - Math.floor(available / 2)) : 0;
  for (let flatIndex = start; flatIndex < Math.min(flat.length, start + available); flatIndex += 1) {
    const row = flat[flatIndex];
    const indent = " ".repeat(Math.min(6, row.depth));
    if (row.kind === "dir") {
      const stats2 = row.additions || row.deletions ? ` +${row.additions}/-${row.deletions}` : "";
      rows.push([{
        text: fit(`  ${indent}${sanitizeTerminalText(row.name)}/${stats2}`, width),
        style: "muted"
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
      target: fileIndex >= 0 ? { kind: "file", index: fileIndex } : void 0
    }]);
  }
  while (rows.length < height) {
    rows.push([{ text: " ".repeat(width), style: "sidebar" }]);
  }
  return rows;
}
function selectedFileRows(file, width, height, requestedOffset, focus, threads) {
  const rows = [];
  const path2 = sanitizeTerminalText(file.path || file.newPath || file.oldPath || "(unknown)");
  const action = sanitizeTerminalText(file.action || "edit").toUpperCase();
  const stats = fileStats(file);
  rows.push([{ text: fit(` ${path2}  ${action}${stats ? `  ${stats}` : ""}`, width), style: "file-header" }]);
  const overviewWidth = width >= 40 ? 2 : 0;
  const contentWidth = width - overviewWidth;
  const filePath = file.path || file.newPath || file.oldPath || "";
  const renderedDiffRows = width >= 76 ? splitDiffRows(file.diff, contentWidth, focus, filePath, threads) : unifiedDiffRows(file.diff, contentWidth, focus, filePath, threads);
  const columnHeader = renderedDiffRows[0] ?? [{ text: " ".repeat(contentWidth), style: "column-header" }];
  const allDiffRows = renderedDiffRows.slice(1);
  const visibleCount = Math.max(0, height - 2);
  const maxScroll = Math.max(0, allDiffRows.length - visibleCount);
  const scrollOffset = Math.max(0, Math.min(maxScroll, Math.floor(requestedOffset)));
  const visibleDiffRows = allDiffRows.slice(scrollOffset, scrollOffset + visibleCount);
  const overview = overviewWidth ? overviewRows(allDiffRows, visibleCount, scrollOffset) : [];
  rows.push([
    ...columnHeader,
    ...overviewWidth ? [{ text: "  ", style: "column-header" }] : []
  ]);
  for (let index = 0; index < visibleCount; index += 1) {
    const content = visibleDiffRows[index] ?? [{ text: " ".repeat(contentWidth), style: "plain" }];
    rows.push([
      ...content,
      ...overviewWidth ? overview[index] : []
    ]);
  }
  while (rows.length < height) {
    rows.push([{ text: " ".repeat(width), style: "plain" }]);
  }
  return { rows: rows.slice(0, height), scrollOffset, maxScroll };
}
function splitDiffRows(diff, width, focus, filePath = "", threads) {
  const gap = 1;
  const half = Math.max(8, Math.floor((width - gap) / 2));
  const rows = [[
    {
      text: fit(" ORIGINAL", half),
      style: focus === "original" ? "column-header-focused" : "column-header",
      target: { kind: "pane", pane: "original" }
    },
    { text: "\u2502", style: "separator" },
    {
      text: fit(" MODIFIED", width - half - 1),
      style: focus === "modified" ? "column-header-focused" : "column-header",
      target: { kind: "pane", pane: "modified" }
    }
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
        style: row.kind === "change" && row.oldText !== void 0 ? "delete" : "context",
        target: { kind: "pane", pane: "original" }
      },
      { text: "\u2502", style: "separator" },
      {
        text: right,
        style: row.kind === "change" && row.newText !== void 0 ? "add" : "context",
        target: { kind: "pane", pane: "modified" }
      }
    ]);
  }
  return rows;
}
function unifiedDiffRows(diff, width, focus, filePath = "", threads) {
  const target = { kind: "pane", pane: "modified" };
  const rows = [[{
    text: fit(" CHANGES", width),
    style: focus === "modified" ? "column-header-focused" : "column-header",
    target
  }]];
  let oldNumber = 0;
  let newNumber = 0;
  for (const line of String(diff ?? "").split(/\r?\n/)) {
    const style = line.startsWith("+") ? "add" : line.startsWith("-") ? "delete" : line.startsWith("@@") ? "hunk" : "context";
    const hunk = line.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
    let lineNo;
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
function overviewRows(diffRows, visibleCount, scrollOffset) {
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
    Math.floor(scrollOffset * visibleCount / total)
  );
  const thumbEnd = Math.max(
    thumbStart,
    Math.min(
      visibleCount - 1,
      Math.ceil((scrollOffset + visibleCount) * visibleCount / total) - 1
    )
  );
  return marks.map((mark, slot) => {
    const thumb = slot >= thumbStart && slot <= thumbEnd;
    return [
      {
        text: mark.delete ? "\u258C" : thumb ? "\u2588" : "\u2502",
        style: mark.delete ? "scroll-delete" : thumb ? "scroll-thumb" : "muted"
      },
      {
        text: mark.add ? "\u2590" : thumb ? "\u2588" : "\u2502",
        style: mark.add ? "scroll-add" : thumb ? "scroll-thumb" : "muted"
      }
    ];
  });
}
function parseUnifiedDiff(diff) {
  const lines = String(diff ?? "").split(/\r?\n/);
  const rows = [];
  let oldNumber = 0;
  let newNumber = 0;
  for (let index = 0; index < lines.length; ) {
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
      const deleted = [];
      const added = [];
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
        const row = { kind: "change" };
        if (deleted[offset] !== void 0) {
          row.oldNumber = oldNumber++;
          row.oldText = deleted[offset];
        }
        if (added[offset] !== void 0) {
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
        newText: line.slice(1)
      });
    }
    index += 1;
  }
  return rows;
}
function emptyReviewRows(width, height) {
  const rows = [[{ text: fit(" No changed files", width), style: "muted" }]];
  while (rows.length < height) {
    rows.push([{ text: " ".repeat(width), style: "plain" }]);
  }
  return rows;
}
function threadOverlayRows(overlay, width) {
  const file = sanitizeTerminalText(overlay.file ?? "");
  const line = overlay.line !== void 0 ? String(overlay.line) : "?";
  const selected = overlay.threads?.find((thread) => thread.taskId === overlay.selectedTaskId) ?? overlay.threads?.[0];
  const preview = sanitizeTerminalText(selected?.body ?? selected?.messages?.[0]?.body ?? "(empty)");
  const composer = sanitizeTerminalText(overlay.composer ?? "");
  return [
    [{ text: "\u2500".repeat(width), style: "border" }],
    [{ text: fit(` THREADS ${file}:${line}`, width), style: "sidebar-title" }],
    [{ text: fit(` > ${sanitizeTerminalText(selected?.taskId ?? "-")} ${sanitizeTerminalText(selected?.status ?? "")} ${preview}`, width), style: "sidebar-selected" }],
    [{ text: fit(` composer ${composer}`, width), style: "status" }],
    [{ text: fit(" n compose   m reply   y resolve   d abandon   t close", width), style: "muted" }],
    [{ text: " ".repeat(width), style: "plain" }]
  ];
}
function threadMark(threads, filePath, line) {
  if (!threads?.length || line === void 0 || !filePath) {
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
function formatSide(number, text, width, filePath = "", threads) {
  const numberText = number === void 0 ? "    " : String(number).padStart(4);
  const mark = threads ? threadMark(threads, filePath, number) : "";
  return fit(`${mark}${numberText} ${sanitizeTerminalText(text ?? "")}`, width);
}
function actionBadge(action) {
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
function fileStats(file) {
  const additions = isRuntimeNumber(file.additions) ? file.additions : 0;
  const deletions = isRuntimeNumber(file.deletions) ? file.deletions : 0;
  return additions || deletions ? `+${additions} -${deletions}` : "";
}
function fit(value, width) {
  const clean = sanitizeTerminalText(value);
  return clean.length >= width ? clean.slice(0, width) : clean.padEnd(width);
}
function fitSegments(segments, width) {
  const output = [];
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
function terminalHelp() {
  return " Tab panes   arrows move   mouse select/scroll   PgUp/PgDn page   h sources   a/c edit   r/s action   q quit ";
}

// src/tdiff/mode.ts
function determineTdiffMode(input) {
  if (input.inputIsTty && input.outputIsTty) {
    return "interactive";
  }
  return input.mutating ? "reject-mutation" : "read-only-text";
}
function assertTdiffMutationAllowed(mode) {
  if (mode !== "interactive") {
    throw new Error("tdiff mutation actions require an interactive terminal");
  }
}

// src/tdiff/terminal.ts
import terminalKit from "terminal-kit";
var { terminal } = terminalKit;
async function withTerminalSession(driver, work, signals = process) {
  let rejectSignal;
  const signal = new Promise((_resolve, reject) => {
    rejectSignal = reject;
  });
  const onSigint = () => rejectSignal(new SodaError({
    sdMessage: "soda: terminal review interrupted by SIGINT.",
    exitCode: 130
  }));
  const onSigterm = () => rejectSignal(new SodaError({
    sdMessage: "soda: terminal review interrupted by SIGTERM.",
    exitCode: 143
  }));
  signals.once("SIGINT", onSigint);
  signals.once("SIGTERM", onSigterm);
  try {
    await driver.enter();
    return await Promise.race([work(), signal]);
  } finally {
    signals.removeListener("SIGINT", onSigint);
    signals.removeListener("SIGTERM", onSigterm);
    await driver.exit();
  }
}
function createTerminalKitDriver(term = terminal) {
  let entered = false;
  let lastMousePosition;
  return {
    enter() {
      term.fullscreen(true);
      entered = true;
      try {
        term.grabInput({ mouse: "button", safe: true });
      } catch (err) {
        term.fullscreen(false);
        entered = false;
        throw err;
      }
    },
    exit() {
      if (!entered) {
        return;
      }
      try {
        term.grabInput(false);
      } finally {
        term.fullscreen(false);
        entered = false;
      }
    },
    width() {
      return term.width;
    },
    height() {
      return term.height;
    },
    draw(frame) {
      term.moveTo(1, 1);
      term.clear();
      for (const row of frame.rows) {
        for (const segment of row) {
          drawSegment(term, segment);
        }
        term.nextLine(1);
      }
    },
    nextCommand(options) {
      return new Promise((resolve) => {
        let settled = false;
        let timer;
        const finish = (command) => {
          if (settled) {
            return;
          }
          settled = true;
          if (timer) {
            clearTimeout(timer);
          }
          term.off("key", onKey);
          term.off("mouse", onMouse);
          resolve(command);
        };
        const onKey = (name) => {
          lastMousePosition = void 0;
          const command = terminalCommand(name);
          if (command) {
            finish(command);
          }
        };
        const onMouse = (name, data) => {
          if (isRuntimeNumber(data?.x) && isRuntimeNumber(data.y)) {
            lastMousePosition = { x: data.x, y: data.y };
          }
          if (name === "MOUSE_WHEEL_UP") {
            finish("scrollUp");
          } else if (name === "MOUSE_WHEEL_DOWN") {
            finish("scrollDown");
          } else if (name === "MOUSE_LEFT_BUTTON_PRESSED") {
            finish("mouseClick");
          }
        };
        term.on("key", onKey);
        term.on("mouse", onMouse);
        if (options?.timeoutMs !== void 0 && options.timeoutMs >= 0 && options.timeoutCommand) {
          timer = setTimeout(() => {
            finish(options.timeoutCommand);
          }, options.timeoutMs);
        }
      });
    },
    mousePosition() {
      return lastMousePosition;
    },
    async prompt(label) {
      term.moveTo(1, term.height);
      term.eraseLine();
      term.noFormat(`${label}: `);
      return await term.inputField().promise ?? "";
    },
    async confirm(label) {
      term.moveTo(1, term.height);
      term.eraseLine();
      term.noFormat(`${label} [y/N] `);
      return await term.yesOrNo({ yes: ["y", "Y"], no: ["n", "N", "ENTER"] }).promise ?? false;
    }
  };
}
function drawSegment(term, segment) {
  const painter = stylePainter(term, segment.style);
  painter.noFormat(segment.text);
}
function stylePainter(term, style) {
  switch (style) {
    case "header":
      return term.bgBlue.white.bold;
    case "sidebar-selected":
      return term.bgBrightBlack.white.bold;
    case "sidebar-title":
    case "column-header":
      return term.cyan.bold;
    case "column-header-focused":
      return term.bgCyan.black.bold;
    case "file-header":
      return term.white.bold;
    case "add":
      return term.green;
    case "delete":
      return term.red;
    case "hunk":
      return term.cyan;
    case "muted":
    case "sidebar":
      return term.gray;
    case "status":
      return term.bgBrightBlack.white;
    case "scroll-add":
      return term.green;
    case "scroll-delete":
      return term.red;
    case "scroll-thumb":
      return term.cyan.bold;
    case "border":
    case "separator":
      return term.brightBlack;
    default:
      return term;
  }
}
function terminalCommand(name) {
  const commands = {
    q: "exit",
    ESCAPE: "exit",
    CTRL_C: "exit",
    DOWN: "scrollDown",
    j: "next",
    UP: "scrollUp",
    k: "previous",
    TAB: "focusNext",
    SHIFT_TAB: "focusPrevious",
    PAGE_DOWN: "pageDown",
    PAGE_UP: "pageUp",
    HOME: "scrollTop",
    END: "scrollBottom",
    h: "source",
    u: "reload",
    L: "toggleLive",
    a: "assign",
    c: "chunk",
    r: "revert",
    R: "revertCl",
    s: "submitCl",
    o: "resolveTakeRef",
    x: "resolveTakeChunk",
    t: "threadOverlay",
    n: "threadCompose",
    m: "threadReply",
    y: "threadResolve",
    d: "threadAbandon"
  };
  if (!Object.hasOwn(commands, name)) {
    return void 0;
  }
  return commands[
    /* SAFETY: asserted as keyof typeof commands. */
    name
  ];
}

// src/review/liveSession.ts
function createReviewLiveSession(now = () => Date.now()) {
  let enabled = false;
  let phase = "idle";
  let generation = 0;
  let lastSuccessAt;
  let error;
  const subscribers = /* @__PURE__ */ new Set();
  const emit = () => {
    const snap = snapshot();
    for (const subscriber of subscribers) {
      subscriber(snap);
    }
  };
  const snapshot = () => {
    const snap = {
      enabled,
      phase,
      generation
    };
    if (lastSuccessAt !== void 0) {
      snap.lastSuccessAt = lastSuccessAt;
    }
    if (error !== void 0) {
      snap.error = error;
    }
    return snap;
  };
  return {
    snapshot,
    subscribe(subscriber) {
      subscribers.add(subscriber);
      subscriber(snapshot());
      return () => {
        subscribers.delete(subscriber);
      };
    },
    setEnabled(next) {
      enabled = next;
      if (!next) {
        phase = "idle";
        error = void 0;
      } else if (phase === "idle" || phase === "error" || phase === "stale") {
        phase = "live";
        error = void 0;
      }
      emit();
    },
    beginRefresh() {
      phase = "refreshing";
      error = void 0;
      emit();
    },
    endRefreshOk(at = now()) {
      generation += 1;
      lastSuccessAt = at;
      error = void 0;
      phase = enabled ? "live" : "idle";
      emit();
    },
    endRefreshError(message) {
      error = message;
      phase = "error";
      emit();
    },
    markStale(message) {
      phase = "stale";
      error = message;
      emit();
    }
  };
}
function formatReviewLiveStatus(snapshot) {
  if (!snapshot.enabled && snapshot.phase === "idle") {
    return "Live off";
  }
  if (snapshot.phase === "refreshing") {
    return "Live refreshing";
  }
  if (snapshot.phase === "stale") {
    return snapshot.error ? `Live stale: ${snapshot.error}` : "Live stale";
  }
  if (snapshot.phase === "error") {
    return snapshot.error ? `Live error: ${snapshot.error}` : "Live error";
  }
  if (snapshot.enabled) {
    return "Live";
  }
  return "Live off";
}

// src/tdiff/actions.ts
function tdiffActionRequiresConfirmation(command) {
  return command !== "assign" && command !== "chunk";
}
function buildTdiffAction(command, selected, input) {
  const file = requiredString(selected.path, "selected file path");
  switch (command) {
    case "assign":
      return { action: "assign", files: [file], cl: requiredString(input.cl, "changelist") };
    case "chunk": {
      const line = Number.parseInt(requiredString(input.line, "line"), 10);
      if (!Number.isInteger(line) || line <= 0) {
        throw new Error("line must be a positive integer");
      }
      return { action: "chunk", file, cl: requiredString(input.cl, "changelist"), line };
    }
    case "revert":
      return { action: "revert", files: [file] };
    case "revertCl":
      return { action: "revertCl", cl: requiredString(selected.cl, "selected changelist") };
    case "submitCl":
      return { action: "submitCl", cl: requiredString(selected.cl, "selected changelist") };
    case "resolveTakeRef":
      return { action: "resolveTakeRef", path: file, ref: requiredString(input.ref, "reference") };
    case "resolveTakeChunk":
      return {
        action: "resolveTakeChunk",
        path: file,
        chunk: requiredString(input.chunk, "chunk"),
        ref: requiredString(input.ref, "reference")
      };
  }
}
function requiredString(value, name) {
  if (!isRuntimeString(value) || value.trim() === "") {
    throw new Error(`${name} is required`);
  }
  return value.trim();
}

// src/tdiff/interactive.ts
var TDIFF_LIVE_POLL_MS = 1e3;
async function runInteractiveTdiff(controller, driver, options) {
  let status = "loading";
  let scrollOffset = 0;
  let lastMaxScroll = 0;
  let focus = "files";
  let lastFrame;
  let pendingWatchReload = false;
  const liveSession = createReviewLiveSession();
  let fsWatch;
  let boundSession = null;
  let overlayOpen = false;
  let overlayComposer = "";
  let selectedTaskId;
  let selectedLine = 1;
  let threads = [];
  const sessionId = `tdiff-${process.pid}`;
  const startedAt = (/* @__PURE__ */ new Date()).toISOString();
  const refreshThreads = () => {
    if (!boundSession) {
      threads = [];
      return;
    }
    try {
      threads = listReviewTasks({
        workspaceDir: boundSession.workspaceDir,
        sessionId: boundSession.sessionId
      });
    } catch {
      threads = [];
      return;
    }
    if (selectedTaskId && !threads.some((thread) => thread.taskId === selectedTaskId)) {
      selectedTaskId = threads[0]?.taskId;
    }
  };
  const handleThreadCommand = async (command, terminal2) => {
    if (command === "threadOverlay") {
      overlayOpen = !overlayOpen;
      refreshThreads();
      return overlayOpen ? "threads open" : "threads closed";
    }
    if (!boundSession) {
      return "review notes are unavailable until a soda workspace session binds";
    }
    overlayOpen = true;
    const file = selectedFilePath(controller);
    if (command === "threadCompose") {
      const body = (await terminal2.prompt("note")).trim();
      overlayComposer = body;
      if (!body) {
        return "compose cancelled";
      }
      const anchor = normalizeReviewTaskAnchor({
        file,
        line: selectedLine
      });
      const postInput = {
        workspaceDir: boundSession.workspaceDir,
        sessionId: boundSession.sessionId,
        body,
        actor: "human"
      };
      if (anchor) {
        postInput.anchor = anchor;
      }
      const task = postReviewTask(postInput);
      selectedTaskId = task.taskId;
      refreshThreads();
      return `note ${task.taskId}`;
    }
    if (!selectedTaskId) {
      refreshThreads();
      selectedTaskId = threads[0]?.taskId;
    }
    if (!selectedTaskId) {
      return "no selected thread";
    }
    if (command === "threadReply") {
      const body = (await terminal2.prompt("reply")).trim();
      overlayComposer = body;
      if (!body) {
        return "reply cancelled";
      }
      postReviewTask({
        workspaceDir: boundSession.workspaceDir,
        sessionId: boundSession.sessionId,
        taskId: selectedTaskId,
        body,
        actor: "human"
      });
      refreshThreads();
      return `reply ${selectedTaskId}`;
    }
    const message = (await terminal2.prompt(command === "threadResolve" ? "resolve message" : "abandon message")).trim();
    overlayComposer = message;
    if (command === "threadResolve") {
      const mutationInput2 = {
        workspaceDir: boundSession.workspaceDir,
        sessionId: boundSession.sessionId,
        taskId: selectedTaskId,
        actor: "human"
      };
      if (message) {
        mutationInput2.message = message;
      }
      resolveReviewTask(mutationInput2);
      refreshThreads();
      return `resolved ${selectedTaskId}`;
    }
    const mutationInput = {
      workspaceDir: boundSession.workspaceDir,
      sessionId: boundSession.sessionId,
      taskId: selectedTaskId,
      actor: "human"
    };
    if (message) {
      mutationInput.message = message;
    }
    abandonReviewTask(mutationInput);
    refreshThreads();
    return `abandoned ${selectedTaskId}`;
  };
  const applyPendingNavigate = async () => {
    if (!boundSession) {
      return false;
    }
    const pending = readPendingReviewNavigate(boundSession.workspaceDir, boundSession.sessionId);
    if (!pending) {
      return false;
    }
    const files = getReviewFiles(
      /* SAFETY: ReviewController snapshots expose normalized JSON records. */
      controller.snapshot().records
    );
    const index = files.findIndex((file) => file.path === pending.target.file);
    if (index < 0) {
      ackReviewNavigateCommand({
        workspaceDir: boundSession.workspaceDir,
        sessionId: boundSession.sessionId,
        commandId: pending.id,
        status: "failed",
        error: `file not in review: ${pending.target.file}`
      });
      status = `navigate failed ${pending.target.file}`;
      return true;
    }
    await controller.selectFileIndex(index);
    if (isRuntimeNumber(pending.target.line)) {
      selectedLine = pending.target.line;
    }
    scrollOffset = 0;
    ackReviewNavigateCommand({
      workspaceDir: boundSession.workspaceDir,
      sessionId: boundSession.sessionId,
      commandId: pending.id,
      status: "applied"
    });
    status = `navigate ${pending.target.file}`;
    return true;
  };
  boundSession = tryBindReviewSession({
    sessionId,
    surface: "tdiff",
    cwd: options?.cwd ?? process.cwd(),
    repoRootHint: options?.repoRoot,
    runtime: {
      kind: "tdiff-process",
      pid: process.pid,
      startedAt,
      heartbeatAt: startedAt,
      // tdiff applies agent navigation from runtime/command.json on liveTick.
      capabilities: ["navigate"]
    }
  });
  const draw = () => {
    const snapshot = controller.snapshot();
    const liveLabel = formatReviewLiveStatus(liveSession.snapshot());
    const frame = renderReviewFrame(snapshot.records, {
      width: driver.width(),
      height: driver.height(),
      selectedFileIndex: snapshot.selectedFileIndex,
      selectedFileId: snapshot.selectedFileId,
      status: snapshot.error || `${status} \xB7 ${liveLabel}`,
      sources: snapshot.sources,
      scrollOffset,
      focus,
      threads,
      overlay: overlayOpen ? {
        open: true,
        file: selectedFilePath(controller),
        line: selectedLine,
        selectedTaskId,
        composer: overlayComposer,
        threads
      } : void 0
    });
    scrollOffset = frame.scrollOffset;
    lastMaxScroll = frame.maxScroll;
    lastFrame = frame;
    driver.draw(frame);
  };
  const applyReload = async (silent) => {
    liveSession.beginRefresh();
    draw();
    try {
      await controller.refresh();
      const snapshot = controller.snapshot();
      if (snapshot.error) {
        liveSession.endRefreshError(snapshot.error);
        status = snapshot.error;
      } else {
        liveSession.endRefreshOk();
        status = silent ? "live updated" : "reloaded";
        tryRefreshReviewSessionStructure(boundSession, snapshot.records);
        refreshThreads();
      }
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      liveSession.endRefreshError(message);
      status = message;
    }
    pendingWatchReload = false;
    draw();
  };
  await withTerminalSession(driver, async () => {
    const unsubscribe = controller.subscribe(draw);
    const unsubscribeLive = liveSession.subscribe(() => {
      draw();
    });
    if (options?.watchRoots?.length) {
      fsWatch = createReviewFsWatch({
        roots: options.watchRoots,
        onChange() {
          pendingWatchReload = true;
          if (liveSession.snapshot().enabled) {
            liveSession.markStale("workspace changed");
          }
        }
      });
    }
    try {
      await Promise.all([controller.refresh(), controller.loadSources()]);
      status = "ready";
      tryRefreshReviewSessionStructure(boundSession, controller.snapshot().records);
      refreshThreads();
      draw();
      while (true) {
        const command = await nextInteractiveCommand(driver);
        if (command === "exit") {
          return;
        }
        if (command === "toggleLive") {
          const next = !liveSession.snapshot().enabled;
          liveSession.setEnabled(next);
          status = next ? "live on" : "live off";
          if (next) {
            await applyReload(true);
          } else {
            draw();
          }
          continue;
        }
        if (command === "reload") {
          await applyReload(false);
          continue;
        }
        if (command === "liveTick") {
          if (pendingWatchReload) {
            await applyReload(true);
          }
          const navigated = await applyPendingNavigate();
          if (navigated && !pendingWatchReload) {
            draw();
          }
          continue;
        }
        if (command === "next" || command === "previous") {
          await controller.selectNextFile(command === "next" ? 1 : -1);
          scrollOffset = 0;
          draw();
          continue;
        }
        if (command === "focusNext" || command === "focusPrevious") {
          focus = cycleFocus(focus, command === "focusNext" ? 1 : -1);
          draw();
          continue;
        }
        if (command === "mouseClick") {
          const mouse = driver.mousePosition();
          const target = mouse && lastFrame ? hitTestReviewFrame(lastFrame, mouse.x, mouse.y) : void 0;
          if (target?.kind === "file") {
            focus = "files";
            await controller.selectFileIndex(target.index);
            scrollOffset = 0;
            continue;
          } else if (target?.kind === "pane") {
            focus = target.pane;
            draw();
          }
          continue;
        }
        if (command === "scrollDown" || command === "scrollUp" || command === "pageDown" || command === "pageUp" || command === "scrollTop" || command === "scrollBottom") {
          const mouse = driver.mousePosition();
          const mouseTarget = mouse && lastFrame ? hitTestReviewFrame(lastFrame, mouse.x, mouse.y) : void 0;
          if (focus === "files" || mouseTarget?.kind === "file") {
            await controller.selectNextFile(
              command === "scrollDown" || command === "pageDown" || command === "scrollBottom" ? 1 : -1
            );
            scrollOffset = 0;
            draw();
            continue;
          }
          const page = Math.max(1, driver.height() - 6);
          const lineStep = mouse ? Math.max(1, Math.floor(page / 4)) : 1;
          if (command === "scrollDown") {
            scrollOffset = Math.min(lastMaxScroll, scrollOffset + lineStep);
          } else if (command === "scrollUp") {
            scrollOffset = Math.max(0, scrollOffset - lineStep);
          } else if (command === "pageDown") {
            scrollOffset = Math.min(lastMaxScroll, scrollOffset + page);
          } else if (command === "pageUp") {
            scrollOffset = Math.max(0, scrollOffset - page);
          } else if (command === "scrollTop") {
            scrollOffset = 0;
          } else {
            scrollOffset = lastMaxScroll;
          }
          draw();
          continue;
        }
        if (command === "threadOverlay" || command === "threadCompose" || command === "threadReply" || command === "threadResolve" || command === "threadAbandon") {
          status = await handleThreadCommand(command, driver);
          draw();
          continue;
        }
        if (command === "source") {
          const source = await driver.prompt("source id");
          if (source) {
            await controller.selectSource(source);
            scrollOffset = 0;
            status = `source ${source}`;
            draw();
          }
          continue;
        }
        const selected = controller.selectedRecord();
        if (!selected) {
          status = "no selected record";
          draw();
          continue;
        }
        try {
          status = `running ${command}`;
          draw();
          const action = buildTdiffAction(
            /* SAFETY: asserted as TdiffMutationCommand. */
            command,
            selected,
            await actionInput(command, driver)
          );
          if (tdiffActionRequiresConfirmation(
            /* SAFETY: asserted as TdiffMutationCommand. */
            command
          ) && !await driver.confirm(`confirm ${command} ${JSON.stringify(action)}`)) {
            status = `${command} cancelled`;
            draw();
            continue;
          }
          await controller.dispatch(action);
          status = `${command} complete`;
        } catch (err) {
          status = err instanceof Error ? err.message : String(err);
        }
        draw();
      }
    } finally {
      unsubscribeLive();
      unsubscribe();
      fsWatch?.close();
      tryDisposeBoundReviewSession(boundSession);
      boundSession = null;
    }
  });
}
async function nextInteractiveCommand(driver) {
  return driver.nextCommand({
    timeoutMs: TDIFF_LIVE_POLL_MS,
    timeoutCommand: "liveTick"
  });
}
function cycleFocus(focus, delta) {
  const panes = ["files", "original", "modified"];
  const index = panes.indexOf(focus);
  return panes[(index + delta + panes.length) % panes.length];
}
function selectedFilePath(controller) {
  const selected = controller.selectedRecord();
  if (selected && "path" in selected && isRuntimeString(selected.path) && selected.path.trim()) {
    return selected.path.trim();
  }
  return "";
}
async function actionInput(command, driver) {
  switch (command) {
    case "assign":
      return { cl: await driver.prompt("target changelist") };
    case "chunk":
      return {
        cl: await driver.prompt("target changelist"),
        line: await driver.prompt("worktree line")
      };
    case "resolveTakeRef":
      return { ref: await driver.prompt("reference") };
    case "resolveTakeChunk":
      return {
        chunk: await driver.prompt("chunk id"),
        ref: await driver.prompt("reference")
      };
    default:
      return {};
  }
}

// src/commands/tdiff.ts
function renderCapturedTdiff(diffPath) {
  const records = normalizeVdiffRecords(readDiffFile(diffPath));
  return renderReviewText(records);
}
function registerTdiff(globals) {
  return async (targetOrOptions, maybeOptions) => {
    const host = globals.host ?? productionHost;
    const target = isRuntimeString(targetOrOptions) || targetOrOptions === void 0 ? targetOrOptions : void 0;
    const options = isRuntimeString(targetOrOptions) || targetOrOptions === void 0 ? maybeOptions ?? {} : targetOrOptions;
    const historyAlias = isReviewHistoryAlias(target);
    try {
      assertReviewSourceSelector("tdiff", target, options);
      assertHistoryDepthAliasOnly("tdiff", historyAlias, options);
      const workingDir = invocationWorkingDir(globals);
      if (options.fromDiff || options.stdin) {
        const records = options.stdin ? readDiffJson(await readStdin(), "stdin") : readDiffFile(resolveFilesystemArtifactPath(workingDir, options.fromDiff ?? ""));
        await presentOffline(globals, records);
        return;
      }
      if (!historyAlias && isRuntimeString(target) && target.toLowerCase().endsWith(".dpk")) {
        const dpkPath = path.isAbsolute(target) ? target : resolveFilesystemArtifactPath(workingDir, target);
        const records = applyVdiffSourceMeta(
          resultSetToRecords(await buildDpkDiffResultSet(workingDir, dpkPath, true)),
          { kind: "dpk", id: target, dpkPath }
        );
        await presentOffline(globals, records);
        return;
      }
      await runTextReadCommand("tdiff", globals, async (ctx) => {
        const providers = liveProviders(ctx, target, options, historyAlias);
        const mode = determineTdiffMode({
          inputIsTty: Boolean(process.stdin.isTTY),
          outputIsTty: Boolean(process.stdout.isTTY),
          mutating: false
        });
        if (mode === "interactive") {
          const controller = new ReviewController(
            providers,
            (action) => {
              assertTdiffMutationAllowed(mode);
              return handleVdiffAction(ctx, action, providers.getManifest);
            }
          );
          await runInteractiveTdiff(controller, createTerminalKitDriver(), {
            watchRoots: [ctx.repoRoot],
            repoRoot: ctx.repoRoot,
            cwd: ctx.globals.workingDir ?? ctx.repoRoot
          });
          return void 0;
        }
        return presentTdiffRecords(await providers.getBundle(), {
          inputIsTty: false,
          outputIsTty: false
        }, historyAlias && providers.getSources ? await providers.getSources() : []);
      });
    } catch (err) {
      handleStandaloneError(err, host);
    }
  };
}
async function presentOffline(globals, records) {
  if (hasInitializedWorkspace(globals.workingDir ?? process.cwd())) {
    await runTextReadCommand("tdiff", globals, () => presentTdiffRecords(records));
    return;
  }
  const text = await presentTdiffRecords(records);
  if (text !== void 0) {
    (globals.host ?? productionHost).out(text);
  }
}
function hasInitializedWorkspace(cwd) {
  try {
    return isWorkspaceInitialized(findRepoRoot(cwd));
  } catch {
    return false;
  }
}
function liveProviders(ctx, target, options, historyAlias) {
  const resolvedSource = historyAlias ? void 0 : resolveReviewSource(ctx, target, options);
  const activeDiffOptions = historyAlias ? { c: (
    /* SAFETY: asserted as string | undefined. */
    void 0
  ), stream: (
    /* SAFETY: asserted as string | undefined. */
    void 0
  ) } : { c: resolvedSource?.c ?? options.c, stream: resolvedSource?.stream ?? options.stream };
  const committedPreviewMode = Boolean(
    options.c || resolvedSource?.kind === "commit" || resolvedSource?.kind === "changelist"
  );
  return createVdiffProviders({
    ctx,
    activeDiffOptions,
    resolvedSource,
    committedPreviewMode,
    ellipsisAlias: historyAlias,
    historyDepth: resolveReviewHistoryDepth(options),
    operations: createVdiffProviderOperations()
  });
}
async function presentTdiffRecords(records, tty = { inputIsTty: Boolean(process.stdin.isTTY), outputIsTty: Boolean(process.stdout.isTTY) }, sources = []) {
  const normalized = normalizeVdiffRecords(records);
  const mode = determineTdiffMode({ ...tty, mutating: false });
  if (mode === "read-only-text") {
    return renderReviewText(normalized, sources);
  }
  const driver = createTerminalKitDriver();
  await withTerminalSession(driver, async () => {
    driver.draw(renderReviewFrame(normalized, { width: driver.width(), height: driver.height() }));
    while (await driver.nextCommand() !== "exit") {
      driver.draw(renderReviewFrame(normalized, { width: driver.width(), height: driver.height() }));
    }
  });
  return void 0;
}
function handleStandaloneError(err, host) {
  if (err instanceof SodaError) {
    host.out(formatErrorJson("tdiff", err));
    host.exit(err.exitCode);
  }
  const message = err instanceof Error ? err.message : String(err);
  host.err(`soda: internal error: ${message}
`);
  host.exit(2);
}
export {
  presentTdiffRecords,
  registerTdiff,
  renderCapturedTdiff
};
