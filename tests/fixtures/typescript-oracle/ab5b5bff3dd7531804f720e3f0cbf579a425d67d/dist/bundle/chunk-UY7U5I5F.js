import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  conflictOwners
} from "./chunk-EUUHL6ZT.js";
import {
  parsePorcelainBlame
} from "./chunk-FNPWLETH.js";
import {
  applyResolution
} from "./chunk-G4T32X7H.js";
import {
  buildDiffResultSet,
  buildStreamPreviewFileRecords,
  buildStreamPreviewManifestRecords,
  expandVdiffRecords,
  orderedChangelists
} from "./chunk-KAL75NID.js";
import {
  listSubmittedHistory
} from "./chunk-7DWCKXNQ.js";
import {
  buildDpkDiffResultSet,
  resolveContentReferences
} from "./chunk-D3WOKZV2.js";
import {
  abandonReviewTask,
  ackReviewNavigateCommand,
  buildReviewFileIndex,
  buildReviewSessionStructure,
  createReviewFileIdentifier,
  createReviewSelectableIdentifier,
  getReviewFileAction,
  getReviewFileAdditions,
  getReviewFileCl,
  getReviewFileDeletions,
  getReviewFileName,
  getReviewFilePath,
  getReviewFilePathContext,
  getReviewFiles,
  listReviewTasks,
  normalizeReviewTaskAnchor,
  postReviewTask,
  readPendingReviewNavigate,
  resolveReviewTask,
  reviewThreadRevision
} from "./chunk-C2G2QTAW.js";
import {
  createReviewSession,
  disposeReviewSession,
  readReviewSession,
  reviewSessionDir,
  updateReviewSessionRuntime,
  writeReviewSessionStructure
} from "./chunk-VM3VG2GU.js";
import {
  revertOpenedFiles
} from "./chunk-KEWHBILB.js";
import {
  chunksOf
} from "./chunk-XDN6JO7E.js";
import {
  invocationWorkingDir,
  resolveFilesystemArtifactPath
} from "./chunk-ANZCHQB5.js";
import {
  submitChangelist
} from "./chunk-AYY57MDC.js";
import {
  readConflicts
} from "./chunk-M3UCV6DB.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  assertNoCarryJournal,
  assertUnsubmitRecoveryAccess,
  depotToRepoRel,
  repoRelative,
  resolveFileArg,
  runDiagnosticCommand,
  runLiveReadCommand,
  toDepotPath,
  withUnsubmitGuard
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  changeSegments,
  chunkSignature,
  currentStream,
  dropAssignments,
  ensureChangelist,
  ensureVdiffBrowserProfileDir,
  findOpenedFile,
  isValidPendingClName,
  joinLines,
  mutatePending,
  normalizePath,
  pal,
  pruneEmptyNamedChangelists,
  readHeadWorktreeForm,
  readPending,
  readStreams,
  recreateVdiffBrowserProfile,
  withLock
} from "./chunk-EV4QPXXP.js";
import {
  createPerfSink,
  findRepoRoot,
  isWorkspaceInitialized,
  launchBrowserWindow,
  launchDetachedVdiffWorker,
  readHeadDirect,
  repoWorkspaceDir,
  terminateDetachedVdiffWorker
} from "./chunk-5OFI3CXK.js";
import {
  SodaError,
  fileNotOpened,
  invalidPendingClName
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  formatErrorJson,
  formatResult
} from "./chunk-RV4J47W2.js";
import {
  isObjectOrNull,
  isRuntimeBoolean,
  isRuntimeFunction,
  isRuntimeNumber,
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/commands/vdiff.ts
import path6 from "node:path";

// src/review/normalize.ts
function normalizeVdiffRecords(records, bundleStore) {
  return (
    /* SAFETY: asserted as NormalizedVdiffRecord[]. */
    expandVdiffRecords(resolveContentReferences(records, bundleStore))
  );
}

// src/review/fileNav.ts
function formatReviewFileCompleteness(position, total, style = "chrome") {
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

// src/review/fileTree.ts
function normalizePath2(path7) {
  return String(path7 ?? "").split("\\").join("/").replace(/^\/+/, "");
}
function segmentName(segment) {
  return segment || "";
}
function createMutableDir(name, dirPath) {
  return {
    kind: "dir",
    name,
    path: dirPath,
    dirs: /* @__PURE__ */ new Map(),
    files: []
  };
}
function ensureChildDir(parent, segment) {
  const existing = parent.dirs.get(segment);
  if (existing) {
    return existing;
  }
  const childPath = parent.path ? `${parent.path}/${segment}` : segment;
  const created = createMutableDir(segmentName(segment), childPath);
  parent.dirs.set(segment, created);
  return created;
}
function countOrZero(value) {
  return isRuntimeNumber(value) && Number.isFinite(value) ? value : 0;
}
function freezeDir(node) {
  const childDirs = [...node.dirs.values()].map(freezeDir);
  const childFiles = [...node.files];
  const children = [...childDirs, ...childFiles].sort((a, b) => {
    const byName = a.name.localeCompare(b.name);
    if (byName !== 0) {
      return byName;
    }
    if (a.kind !== b.kind) {
      return a.kind === "dir" ? -1 : 1;
    }
    if (a.kind === "file" && b.kind === "file") {
      return a.entry.cl.localeCompare(b.entry.cl);
    }
    return 0;
  });
  let additions = 0;
  let deletions = 0;
  let fileCount = 0;
  for (const child of children) {
    additions += child.additions;
    deletions += child.deletions;
    fileCount += child.fileCount;
  }
  return {
    kind: "dir",
    name: node.name,
    path: node.path,
    children,
    additions,
    deletions,
    fileCount
  };
}
function buildReviewPathTree(entries) {
  const root = createMutableDir("", "");
  for (const entry of entries) {
    const normalized = normalizePath2(entry.path);
    const segments = normalized.split("/").filter(Boolean);
    if (segments.length === 0) {
      continue;
    }
    let cursor = root;
    for (let i = 0; i < segments.length - 1; i += 1) {
      cursor = ensureChildDir(cursor, segments[i]);
    }
    const leafName = segments[segments.length - 1];
    cursor.files.push({
      kind: "file",
      name: leafName,
      path: normalized,
      entry,
      additions: countOrZero(entry.additions),
      deletions: countOrZero(entry.deletions),
      fileCount: 1
    });
  }
  return freezeDir(root);
}
function isExpanded(dirPath, options) {
  if (options.expandAll) {
    return true;
  }
  const expanded = options.expandedPaths;
  if (!expanded) {
    return dirPath === "";
  }
  return expanded.has(dirPath);
}
function flattenReviewPathTree(root, options = {}) {
  const rows = [];
  function walk(node, depth) {
    if (node.kind === "file") {
      rows.push({
        kind: "file",
        depth,
        path: node.path,
        name: node.name,
        entry: node.entry,
        additions: node.additions,
        deletions: node.deletions
      });
      return;
    }
    const expanded = isExpanded(node.path, options);
    rows.push({
      kind: "dir",
      depth,
      path: node.path,
      name: node.name || "/",
      expanded,
      additions: node.additions,
      deletions: node.deletions,
      fileCount: node.fileCount
    });
    if (!expanded) {
      return;
    }
    for (const child of node.children) {
      walk(child, depth + 1);
    }
  }
  for (const child of root.children) {
    walk(child, 0);
  }
  return rows;
}

// src/vdiff/reviewStream.ts
function getReviewStreamFiles(bundle) {
  return getReviewFiles(bundle);
}
function getReviewStreamFilePath(file) {
  return getReviewFilePath(file);
}
function getReviewStreamFileCl(file) {
  return getReviewFileCl(file);
}
function getReviewStreamFileAction(file) {
  return getReviewFileAction(file);
}
function getReviewStreamFileName(file) {
  return getReviewFileName(file);
}
function getReviewStreamFilePathContext(file) {
  return getReviewFilePathContext(file);
}
function getReviewStreamFileAdditions(file) {
  return getReviewFileAdditions(file);
}
function getReviewStreamFileDeletions(file) {
  return getReviewFileDeletions(file);
}
function createReviewStreamFileIdentifier(file) {
  return createReviewFileIdentifier(file);
}
function buildReviewStreamFileId(file) {
  const path7 = encodeURIComponent(getReviewFilePath(file));
  const cl = encodeURIComponent(getReviewFileCl(file));
  return `review-stream-${cl}-${path7}`;
}
function buildReviewStreamJumpTargetId(file) {
  return `${buildReviewStreamFileId(file)}-jump`;
}

// src/vdiff/html.ts
var SODA_FAVICON_SVG = `<svg viewBox="0 0 300 300" xmlns="http://www.w3.org/2000/svg"><style>rect,circle{fill:#0d1117}@media(prefers-color-scheme:dark){rect,circle{fill:#e6edf3}}</style><g transform="translate(150 150)"><g>` + Array.from({ length: 24 }, (_unused, i) => `<rect x="-9" y="-133" width="18" height="34" rx="5" transform="rotate(${i * 15})"/>`).join("") + `</g><circle r="116"/></g></svg>`;
var SODA_FAVICON_DATA_URI = `data:image/svg+xml;base64,${Buffer.from(SODA_FAVICON_SVG).toString("base64")}`;
function sidebarMetaFromBundle(bundle) {
  const meta = (
    /* SAFETY: asserted as SidebarClMeta | undefined. */
    bundle.find((record) => record.kind === "meta")
  );
  return meta ?? {};
}
function isAnonymousSidebarCl(cl, meta) {
  const name = String(cl || "default").trim() || "default";
  if (name === "default") {
    return true;
  }
  const stream = String(meta.stream || "");
  if (stream && name === stream) {
    return true;
  }
  if (String(meta.previewKind || "") === "stream") {
    const preview = String(meta.previewStream || stream || "");
    if (preview && name === preview) {
      return true;
    }
  }
  return false;
}
function renderSidebarTreeRows(entries) {
  if (!entries.length) {
    return "";
  }
  const flat = flattenReviewPathTree(buildReviewPathTree(entries), { expandAll: true });
  return flat.map((row) => {
    const depthPad = Math.max(0, row.depth) * 12;
    if (row.kind === "dir") {
      const path8 = escapeHtml(row.path);
      const name = escapeHtml(row.name);
      const stats2 = row.additions || row.deletions ? `<span class="tree-dir-stats"><span class="tree-stat-add">+${row.additions}</span><span class="tree-stat-del">-${row.deletions}</span></span>` : "";
      return `<div class="tree-dir" data-tree-dir data-tree-path="${path8}" data-expanded="true" style="padding-left:${12 + depthPad}px"><span class="tree-dir-twist">\u25BE</span><span class="tree-dir-name">${name}</span>${stats2}</div>`;
    }
    const entry = row.entry;
    const path7 = escapeHtml(entry.path);
    const fileName = escapeHtml(entry.name);
    const pathContext = escapeHtml(entry.pathContext);
    const cl = escapeHtml(entry.cl);
    const rawAction = entry.action;
    const actionKey = rawAction ? rawAction.toLowerCase() === "delete" ? "delete" : rawAction.toLowerCase() === "add" ? "add" : rawAction.toLowerCase() === "edit" ? "edit" : rawAction.toLowerCase() === "rename" ? "rename" : "other" : "edit";
    const actionClass = `act-${actionKey}`;
    const statusLetter = actionKey === "add" ? "A" : actionKey === "delete" ? "D" : actionKey === "rename" ? "R" : actionKey === "edit" ? "M" : "?";
    const fileKey = escapeHtml(entry.id);
    const title = escapeHtml(rawAction ? `${rawAction}: ${entry.path}` : entry.path);
    const stats = row.additions || row.deletions ? `<span class="file-tree-stats"><span class="tree-stat-add">+${row.additions}</span><span class="tree-stat-del">-${row.deletions}</span></span>` : "";
    return `<div class="cl-file" data-review-stream-file-row data-review-stream-file-name="${fileName}" data-review-stream-file-path="${path7}" data-review-stream-file-path-context="${pathContext}" data-review-stream-file-cl="${cl}" data-review-stream-file-key="${fileKey}" data-cl-file="${path7}" data-cl="${cl}" title="${title}" style="padding-left:${14 + depthPad}px"><span class="file-row-meta"><span class="file-name">${fileName}</span>${stats}</span><span class="file-action ${actionClass}" aria-label="${escapeHtml(rawAction || "edit")}">${statusLetter}</span></div>`;
  }).join("");
}
function renderSidebarMarkup(bundle) {
  const index = buildReviewFileIndex(bundle);
  if (!index.files.length) {
    return `<div id="cl-files"></div>`;
  }
  const meta = sidebarMetaFromBundle(bundle);
  const anonymous = [];
  const named = /* @__PURE__ */ new Map();
  for (const entry of index.files) {
    if (isAnonymousSidebarCl(entry.cl, meta)) {
      anonymous.push(entry);
      continue;
    }
    const key = entry.cl;
    const bucket = named.get(key);
    if (bucket) {
      bucket.push(entry);
    } else {
      named.set(key, [entry]);
    }
  }
  if (!named.size) {
    return `<div id="cl-files">${renderSidebarTreeRows(index.files)}</div>`;
  }
  const namedOrder = [...named.keys()].sort((a, b) => a.localeCompare(b));
  const parts = [];
  if (anonymous.length) {
    parts.push(renderSidebarTreeRows(anonymous));
  }
  for (const cl of namedOrder) {
    const files = named.get(cl) ?? [];
    const safeCl = escapeHtml(cl);
    parts.push(
      `<div class="cl-group" data-cl-group="${safeCl}"><div class="cl-group-head" data-cl-name="${safeCl}"><span class="cl-group-name">${safeCl}</span></div><div class="cl-group-body">${renderSidebarTreeRows(files)}</div></div>`
    );
  }
  return `<div id="cl-files">${parts.join("")}</div>`;
}
function renderReviewStreamMarkup(bundle) {
  const files = getReviewStreamFiles(bundle);
  if (!files.length) {
    return `<div class="continuous-review-stream continuous-review-stream-empty" data-review-stream><div class="review-stream-main"><div class="review-stream-placeholder">No changed files</div></div></div>`;
  }
  const sections = files.map((file) => {
    const path7 = escapeHtml(getReviewStreamFilePath(file));
    const fileName = escapeHtml(getReviewStreamFileName(file));
    const pathContext = escapeHtml(getReviewStreamFilePathContext(file));
    const cl = escapeHtml(getReviewStreamFileCl(file));
    const rawAction = getReviewStreamFileAction(file) || "edit";
    const action = escapeHtml(rawAction);
    const additions = getReviewStreamFileAdditions(file);
    const deletions = getReviewStreamFileDeletions(file);
    const statsMarkup = additions !== null || deletions !== null ? `<div class="review-stream-file-stats">${additions !== null ? `<span class="review-stream-stat review-stream-stat-add">+${additions}</span>` : ""}${deletions !== null ? `<span class="review-stream-stat review-stream-stat-del">-${deletions}</span>` : ""}</div>` : "";
    const pathContextLine = pathContext ? `<span class="review-stream-file-section-sep" aria-hidden="true">\xB7</span><span class="review-stream-file-section-path-context">${pathContext}</span>` : "";
    const fileKey = escapeHtml(createReviewStreamFileIdentifier(file));
    const contextControls = `<div class="seg file-context-controls" role="group" aria-label="Context for ${fileName}" data-file-context-controls data-review-stream-file-key="${fileKey}"><button class="seg-btn file-ctx-btn active" type="button" data-file-ctx-mode="changes" data-review-stream-file-key="${fileKey}">Changes</button><button class="seg-btn file-ctx-btn" type="button" data-file-ctx-mode="all" data-review-stream-file-key="${fileKey}">All</button></div>`;
    const jumpTargetId = buildReviewStreamJumpTargetId(file);
    return `<section id="${jumpTargetId}" class="review-stream-file-section" data-review-stream-jump-target data-review-stream-section-target data-review-stream-file-path="${path7}" data-review-stream-file-cl="${cl}" data-review-stream-file-key="${fileKey}"><div class="review-stream-file-section-header" data-review-stream-file-header data-review-stream-file-action="${action}"><div class="review-stream-file-section-heading" title="${path7}"><div class="review-stream-file-section-title-line"><span class="review-stream-file-section-title">${fileName}</span>${pathContextLine}</div></div><div class="review-stream-file-section-meta">${contextControls}${statsMarkup}</div></div><div class="review-stream-placeholder" data-review-stream-hydration="deferred">Loading ${path7}\u2026</div></section>`;
  }).join("");
  return `<div class="continuous-review-stream" data-review-stream><div class="review-stream-main">${sections}</div><div class="change-overview" data-change-overview="scrollbar"></div></div>`;
}
function renderVdiffHtml(bundle, title = "sd vdiff", options) {
  const perfEnabled = isRuntimeBoolean(options) ? options : options?.perfEnabled === true;
  const historyMode = isObjectOrNull(options) && options !== null ? options.historyMode === true : false;
  const live = isObjectOrNull(options) && options !== null ? options.live === true : false;
  const liveDefault = isObjectOrNull(options) && options !== null ? options.liveDefault === true : false;
  const historyModeLiteral = historyMode ? "true" : "false";
  const liveDefaultLiteral = liveDefault ? "true" : "false";
  const resolvedBundle = normalizeVdiffRecords(bundle);
  const json = escapeJsonForHtml(JSON.stringify(resolvedBundle));
  const perfEnabledLiteral = perfEnabled ? "true" : "false";
  const sourceMeta = (
    /* SAFETY: asserted as JsonObject | undefined. */
    resolvedBundle.find((record) => record.kind === "meta")
  );
  const sourceKind = String(sourceMeta?.sourceKind || sourceMeta?.previewKind || "");
  const sourceId = String(sourceMeta?.sourceId || sourceMeta?.previewStream || sourceMeta?.previewCommit || "");
  const workspaceStream = String(sourceMeta?.stream || "");
  const sourceRedundant = sourceKind === "stream" && sourceId !== "" && sourceId === workspaceStream;
  const sourceValue = sourceKind === "stream" ? `stream: ${sourceId}` : sourceKind === "commit" ? `commit: ${sourceId}` : sourceKind === "changelist" ? `changelist: ${sourceId}` : sourceId;
  const sourceMarkup = sourceKind && sourceId && !sourceRedundant ? `<span class="ws-source-label">Resolved source</span><span class="ws-source-value">${escapeHtml(sourceValue)}</span>` : "";
  const sidebarMarkup = renderSidebarMarkup(resolvedBundle);
  const reviewStreamMarkup = renderReviewStreamMarkup(resolvedBundle);
  const historyColumnMarkup = historyMode ? `<div class="col" id="col-history">
<nav id="history-pane" data-vdiff-history-pane>
  <div id="history-head">History</div>
  <div id="history-list" data-vdiff-history-list>
    <div class="hist-empty">Loading history\u2026</div>
  </div>
</nav>
  <div class="rail" id="hist-rail" title="Expand history"><span class="rail-chevron">\u203A</span><span class="rail-label">History</span></div>
  <div class="col-gutter" id="hist-gutter" data-vdiff-gutter="history" title="Drag to resize, click to collapse"><button class="gutter-tab" id="hist-tab" type="button" title="Collapse / expand history">\u2039</button></div>
</div>
` : "";
  const filesCollapsible = historyMode || live;
  const filesColOpen = filesCollapsible ? `<div class="col" id="col-files">
` : "";
  const filesRailGutterMarkup = filesCollapsible ? `
  <div class="rail" id="files-rail" title="Expand files"><span class="rail-chevron">\u203A</span><span class="rail-label">Files</span></div>
  <div class="col-gutter" id="files-gutter" data-vdiff-gutter="files" title="Drag to resize, click to collapse"><button class="gutter-tab" id="files-tab" type="button" title="Collapse / expand files">\u2039</button></div>
</div>` : "";
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escapeHtml(title)}</title>
<link rel="icon" href="${SODA_FAVICON_DATA_URI}">

<style>
*,*::before,*::after{box-sizing:border-box}
:root{
  /* Empty canvas is pure black. Surface stays only for raised chrome (bars, menus). */
  --bg:#000;--surface:#0d1117;--border:#30363d;
  --fg:#e6edf3;--muted:#7d8590;--accent:#58a6ff;
  --add:#0f2a1e;--del:#2a0f12;--sel:#1c2d3f;
  color-scheme:dark;
}
html,body{margin:0;height:100%;overflow:hidden}
body{font:13px/1.5 ui-sans-serif,system-ui,-apple-system,sans-serif;background:var(--bg);color:var(--fg);display:grid;grid-template-columns:var(--filesW,260px) minmax(0,1fr);grid-template-rows:100vh}
body.history-mode{grid-template-columns:var(--histW,240px) var(--filesW,260px) minmax(0,1fr)}
#history-pane{background:var(--surface);border-right:1px solid var(--border);display:flex;flex-direction:column;min-height:0;overflow:hidden}
#history-head{padding:14px 12px 10px;border-bottom:1px solid var(--border);flex-shrink:0;font-size:12px;font-weight:600;color:var(--muted);text-transform:uppercase;letter-spacing:.04em}
#history-list{overflow:auto;min-height:0;flex:1;padding:4px 0}
.hist-item{display:flex;flex-direction:column;gap:2px;padding:6px 12px;cursor:pointer;border-left:2px solid transparent;color:var(--fg)}
.hist-item:hover{background:var(--bg)}
.hist-item.active{border-left-color:var(--accent);background:var(--bg)}
.hist-item-desc{font-size:12px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.hist-item-meta{font-size:11px;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;font-family:ui-monospace,SFMono-Regular,Consolas,monospace}
.hist-empty{color:var(--muted);font-size:12px;padding:8px 12px}
.col{position:relative;display:flex;flex-direction:column;min-height:0;min-width:0;overflow:hidden;padding-right:10px}
body.hist-collapsed #history-pane{display:none}
body:not(.hist-collapsed) #hist-rail{display:none}
body.files-collapsed #sidebar{display:none}
body:not(.files-collapsed) #files-rail{display:none}
body.hist-collapsed #hist-gutter,body.files-collapsed #files-gutter{display:none}
body.hist-collapsed #col-history,body.files-collapsed #col-files{padding-right:0}
.rail{flex:1;display:flex;flex-direction:column;align-items:center;gap:12px;padding:10px 0;cursor:pointer;transition:background .12s}
.rail:hover{background:#1a3a5a}
.rail:hover .rail-label,.rail:hover .rail-chevron{color:#cfe4ff}
.rail-chevron{color:#7fb0e6;font-size:12px;line-height:1;user-select:none;transition:color .12s}
.rail-label{writing-mode:vertical-rl;text-orientation:mixed;font-size:10px;font-weight:700;text-transform:uppercase;letter-spacing:.12em;color:var(--muted);user-select:none}
.col-gutter{position:absolute;top:0;right:0;width:10px;height:100%;z-index:5;cursor:col-resize;background:#132c44;border-left:1px solid #315f8c;display:flex;align-items:center;justify-content:center;transition:background .12s}
.col-gutter:hover{background:#1a3a5a}
.col-gutter.dragging{background:#22557f}
.gutter-tab{position:relative;z-index:6;cursor:pointer;color:#7fb0e6;background:transparent;border:0;width:100%;padding:8px 0;font-size:10px;line-height:1;display:flex;align-items:center;justify-content:center;transition:color .12s}
.gutter-tab:hover{color:#fff}
#sidebar{background:var(--bg);border-right:1px solid var(--border);display:flex;flex-direction:column;min-height:0}
#ws-head{padding:10px 10px 8px;border-bottom:1px solid var(--border);flex-shrink:0}
.ws-path{font-size:12px;font-weight:600;color:var(--fg);font-family:ui-monospace,SFMono-Regular,Consolas,monospace;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;direction:rtl;text-align:left;cursor:pointer}
.ws-path:hover{color:var(--accent)}
.ws-ref{font-size:11px;color:var(--muted);margin-top:2px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.ws-ref .ws-stream{color:var(--accent);cursor:pointer}
.ws-ref .ws-stream:hover{text-decoration:underline}
.ws-source{margin-top:4px;font-size:11px;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.ws-source[hidden]{display:none}
.ws-source-label{font-weight:700;color:var(--fg)}
.ws-source-value{margin-left:3px;color:var(--accent)}
.ws-mode{margin-top:6px;padding:4px 7px;border:1px solid rgba(210,153,34,.55);border-radius:7px;background:rgba(210,153,34,.12);color:#d29922;font-size:11px;font-weight:700;letter-spacing:.02em}
.ws-mode[hidden]{display:none}
.ws-mode small{display:block;margin-top:1px;color:var(--muted);font-weight:500;letter-spacing:0}
.ws-stats{display:inline-flex;gap:7px;font-family:ui-monospace,SFMono-Regular,Consolas,monospace}
.ws-stat{font-weight:700}
.ws-stat-add{color:#3fb950}
.ws-stat-edit{color:#d29922}
.ws-stat-del{color:#f85149}
.ws-stat-other{color:var(--muted)}
.ws-stat-conf{color:#f85149}
#cl-list{flex:1;overflow-y:auto;padding:2px 0;background:var(--bg)}
.cl-section-head{font-size:10px;font-weight:700;text-transform:uppercase;letter-spacing:.08em;color:var(--muted);padding:6px 10px 2px;user-select:none}
.cl-name{font-size:11px;font-weight:600;color:var(--muted);padding:4px 10px 1px;user-select:none}
.cl-group{border:1px solid var(--border);border-radius:8px;margin:4px 6px 8px;background:var(--bg);overflow:hidden}
.cl-group-head{display:flex;justify-content:flex-end;align-items:center;padding:4px 8px 2px;user-select:none}
.cl-group-name{font-size:10px;font-weight:700;letter-spacing:.02em;color:var(--accent);background:rgba(88,166,255,.12);border:1px solid rgba(88,166,255,.28);border-radius:999px;padding:1px 7px;max-width:100%;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.cl-group-body{padding:0 0 4px}
.cl-file{display:grid;grid-template-columns:minmax(0,1fr) auto;gap:6px;align-items:center;padding:2px 8px 2px 12px;cursor:pointer;color:var(--fg);font-size:11px;line-height:1.25;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;white-space:nowrap;border-radius:6px}
.cl-file:hover{background:var(--sel)}
.cl-file.active{background:var(--sel);color:var(--accent);box-shadow:inset 0 0 0 1px rgba(88,166,255,.55)}
.cl-file.selected:not(.active){background:var(--sel);box-shadow:inset 2px 0 0 var(--muted)}
.cl-file.file-filter-hidden{display:none}
.tree-dir{display:flex;align-items:center;gap:4px;padding:1px 10px;cursor:pointer;color:var(--muted);font-size:10px;line-height:1.25;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;user-select:none}
.tree-dir:hover{background:var(--sel);color:var(--fg)}
.tree-dir-twist{width:10px;display:inline-block;color:var(--muted)}
.tree-dir-name{font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.tree-dir-stats,.file-tree-stats{margin-left:auto;display:inline-flex;gap:4px;font-size:10px;font-variant-numeric:tabular-nums;flex-shrink:0}
.tree-stat-add{color:#3fb950}.tree-stat-del{color:#f85149}
.file-cl{font-size:10px;color:var(--muted);margin-left:4px;flex-shrink:0}
#file-search-wrap{padding:6px 10px 4px;border-bottom:1px solid var(--border);flex-shrink:0;display:flex;flex-direction:column;gap:4px}
#file-search{width:100%;box-sizing:border-box;border:1px solid var(--border);border-radius:6px;background:var(--bg);color:var(--fg);padding:4px 7px;font:11px/1.2 ui-sans-serif,system-ui,sans-serif}
#file-search:focus{outline:1px solid var(--accent);outline-offset:0}
#ws-completeness{font-size:10px;color:var(--muted);font-variant-numeric:tabular-nums}
.file-action{display:inline-flex;align-items:center;justify-content:flex-end;min-width:12px;background:transparent;border:0;border-radius:0;font-size:11px;font-weight:700;letter-spacing:.02em;line-height:1;flex-shrink:0;user-select:none}
.file-row-meta{display:flex;flex-direction:row;align-items:center;min-width:0;gap:6px}
.file-name{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-weight:600;min-width:0}
.file-path-context{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-size:10px;color:var(--muted)}
.file-action.act-add{color:#3fb950}.file-action.act-edit{color:#d29922}.file-action.act-delete{color:#f85149}.file-action.act-rename{color:#a371f7}.file-action.act-other{color:var(--muted)}
.file-action.conflict-badge{color:#fff;background:#f85149;border-radius:3px;padding:0 4px;font-size:9px}
#file-pane{display:flex;flex-direction:column;overflow:hidden;background:var(--bg)}
#pane-bar{display:flex;align-items:center;justify-content:space-between;gap:8px;padding:6px 44px 6px 12px;background:var(--surface);border-bottom:1px solid var(--border);flex-shrink:0;min-height:36px}
.pane-actions{display:flex;align-items:center;gap:12px;flex-shrink:0}
.seg{display:inline-flex;border:1px solid var(--border);border-radius:7px;overflow:hidden;background:var(--bg)}
.seg-btn{border:none;border-radius:0;background:transparent;color:var(--muted);padding:4px 13px;font-size:11px;font-weight:600;transition:background .12s,color .12s}
.seg-btn+.seg-btn{border-left:1px solid var(--border)}
.seg-btn:hover{background:var(--sel);color:var(--fg)}
.seg-btn.active{background:var(--accent);color:#0d1117}
.icon-btn{width:27px;height:27px;padding:0;display:inline-flex;align-items:center;justify-content:center;color:var(--muted);flex:0 0 auto}
.icon-btn:hover{color:var(--fg)}
.icon-btn svg{display:block}
.icon-btn.spinning{background:#da3633;border-color:#f85149;color:#fff;cursor:wait}
.icon-btn.spinning svg{animation:spin .7s linear infinite}
.icon-btn.blame-toggle.is-disabled{opacity:.45;cursor:not-allowed}
.icon-btn.blame-toggle.active{border-color:var(--accent)}
.dtbl .blame{width:78px;max-width:78px;padding:1px 6px;border-right:1px solid var(--border);color:var(--muted);font-size:10px;line-height:1.2;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;vertical-align:top;user-select:none}
.dtbl .blame[role="button"]{cursor:pointer}
.dtbl .blame[role="button"]:focus-visible{outline:1px solid var(--accent);outline-offset:-1px}
.dtbl .blame.blame-state-loading{color:var(--accent)}
.dtbl .blame.blame-state-failed{color:#f85149}
.dtbl .blame.blame-state-unsupported{color:var(--muted)}
.dtbl .blame.blame-state-synthetic{color:#d29922}
.dtbl .blame.blame-state-uncommitted{color:#58a6ff}
.dtbl .blame.blame-state-missing-cl{color:#f85149}
.blame-unsupported{padding:8px 10px 2px;color:var(--muted);font-size:11px}
@keyframes spin{to{transform:rotate(360deg)}}
#live-toggle.active{border-color:#3fb950;color:#3fb950;background:rgba(63,185,80,.12)}
#live-toggle[data-live-phase="stale"]{border-color:#d29922;color:#d29922;background:rgba(210,153,34,.12)}
#live-toggle[data-live-phase="error"]{border-color:#f85149;color:#f85149;background:rgba(248,81,73,.12)}
#live-status{font-size:11px;color:var(--muted);min-width:4.5em;padding:0 4px}
#live-status[data-live-phase="live"]{color:#3fb950}
#live-status[data-live-phase="stale"]{color:#d29922}
#live-status[data-live-phase="error"]{color:#f85149}
#live-status[data-live-phase="refreshing"]{color:var(--accent)}
#pane-content{flex:1;min-height:0;display:flex;flex-direction:column;overflow:hidden;background:var(--bg)}
#empty{display:flex;align-items:center;justify-content:center;height:100%;color:var(--muted);font-size:13px}
button{font:inherit;color:var(--fg);background:var(--surface);border:1px solid var(--border);border-radius:6px;padding:3px 8px;cursor:pointer;font-size:11px;transition:background .1s}
button:hover{background:var(--sel)}
button.active{border-color:var(--accent);color:var(--accent)}
.file-edit-lock{width:24px;height:24px;padding:0;display:inline-flex;align-items:center;justify-content:center;flex:0 0 auto}
.file-edit-lock-icon{width:14px;height:14px;fill:none;stroke:currentColor;stroke-linecap:round;stroke-linejoin:round;stroke-width:1.5}
.file-edit-lock[data-edit-state="locked"]{border-color:#d29922;background:rgba(210,153,34,.12);color:#d29922}
.file-edit-lock[data-edit-state="unlocked"]{border-color:#3fb950;background:rgba(63,185,80,.12);color:#3fb950}
.file-edit-lock[data-edit-state="read-only"]{border-color:var(--muted);background:transparent;color:var(--muted);cursor:not-allowed}
.dtbl{width:100%;table-layout:fixed;border-collapse:collapse;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:12px;tab-size:4}
.dtbl .ln{width:46px;text-align:right;padding:1px 10px 1px 12px;color:var(--muted);user-select:none;vertical-align:top;white-space:nowrap;position:relative}
.thread-chip{position:absolute;left:2px;top:50%;transform:translateY(-50%);min-width:14px;height:14px;padding:0 3px;border-radius:7px;font:10px/14px ui-sans-serif,system-ui,sans-serif;font-weight:700;text-align:center;cursor:pointer;border:1px solid transparent;z-index:2}
.thread-chip.st-active{background:#1f6feb;color:#fff;border-color:#388bfd}
.thread-chip.st-waiting{background:#9e6a03;color:#fff;border-color:#d29922}
.thread-chip.st-claimed{background:#8957e5;color:#fff;border-color:#a371f7}
.thread-chip.st-resolved{background:#238636;color:#fff;border-color:#3fb950}
.thread-chip.st-abandoned{background:#484f58;color:#c9d1d9;border-color:#6e7681}
.thread-chip.multi{min-width:18px}
.thread-add{position:absolute;left:2px;top:50%;transform:translateY(-50%);width:12px;height:12px;padding:0;border:0;border-radius:2px;background:transparent;color:var(--accent);font:11px/12px ui-sans-serif,system-ui,sans-serif;cursor:pointer;opacity:0;z-index:2}
tr:hover .thread-add{opacity:1}
.thread-add:hover,.thread-add:focus{opacity:1;color:#fff}
#thread-panel{position:fixed;top:0;right:0;width:min(380px,92vw);height:100%;background:var(--surface);border-left:1px solid var(--border);display:flex;flex-direction:column;z-index:50;transform:translateX(100%);transition:transform .15s ease;box-shadow:none}
#thread-panel.open{transform:translateX(0);box-shadow:-8px 0 24px rgba(0,0,0,.35)}
#thread-panel-head{display:flex;align-items:center;gap:8px;padding:10px 12px;border-bottom:1px solid var(--border);flex-shrink:0}
#thread-panel-head h2{margin:0;font-size:13px;font-weight:600;flex:1}
#thread-panel-head button,#thread-actions button,#thread-composer button{font:12px/1.2 ui-sans-serif,system-ui,sans-serif;border:1px solid var(--border);background:#21262d;color:var(--fg);border-radius:6px;padding:5px 8px;cursor:pointer}
#thread-panel-head button:hover,#thread-actions button:hover,#thread-composer button:hover{border-color:var(--accent)}
#thread-filter{display:flex;gap:6px;padding:8px 12px;border-bottom:1px solid var(--border);flex-shrink:0}
#thread-filter label{font-size:11px;color:var(--muted);display:flex;align-items:center;gap:4px;cursor:pointer}
#thread-list{list-style:none;margin:0;padding:0;overflow:auto;flex:0 0 28%;border-bottom:1px solid var(--border)}
#thread-list li{padding:8px 12px;border-bottom:1px solid #21262d;cursor:pointer}
#thread-list li:hover,#thread-list li.active{background:var(--sel)}
#thread-list .t-meta{font-size:11px;color:var(--muted)}
#thread-list .t-body{font-size:12px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
#thread-detail{flex:1;min-height:0;display:flex;flex-direction:column}
#thread-detail-empty{padding:16px 12px;color:var(--muted);font-size:12px}
#thread-transcript{flex:1;overflow:auto;padding:10px 12px;display:flex;flex-direction:column;gap:8px}
.thread-msg{border:1px solid var(--border);border-radius:8px;padding:8px 10px;background:#0d1117}
.thread-msg.role-human{border-color:#388bfd55}
.thread-msg.role-agent{border-color:#3fb95055}
.thread-msg .m-head{font-size:11px;color:var(--muted);margin-bottom:4px}
.thread-msg .m-body{font-size:12px;white-space:pre-wrap;word-break:break-word}
#thread-actions{display:flex;gap:6px;padding:8px 12px;border-top:1px solid var(--border);flex-shrink:0}
#thread-composer{display:flex;flex-direction:column;gap:6px;padding:8px 12px 12px;border-top:1px solid var(--border);flex-shrink:0}
#thread-composer textarea{width:100%;min-height:64px;resize:vertical;background:#0d1117;color:var(--fg);border:1px solid var(--border);border-radius:6px;padding:8px;font:12px/1.4 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}
#thread-composer .row{display:flex;gap:6px;justify-content:flex-end}
#thread-badge{position:fixed;top:10px;right:12px;z-index:45;min-width:22px;height:22px;padding:0 7px;border-radius:11px;background:#1f6feb;color:#fff;font:11px/22px ui-sans-serif,system-ui,sans-serif;font-weight:700;text-align:center;cursor:pointer;border:1px solid #388bfd;display:none}
#thread-badge.on{display:inline-block}
#thread-badge.warn{background:#9e6a03;border-color:#d29922}
.dtbl .mk{width:0;max-width:0;padding:0;border:0;overflow:hidden;color:transparent;font-size:0;line-height:0;user-select:none;vertical-align:top}
.dtbl .tx{padding:1px 10px;white-space:pre-wrap;overflow-wrap:anywhere;word-break:break-word;vertical-align:top}
.dtbl tr.add{background:var(--add);box-shadow:inset 3px 0 0 #3fb950}
.dtbl tr.del{background:var(--del);box-shadow:inset 3px 0 0 #f85149}
.dtbl tr.add .tx,.dtbl tr.del .tx{outline:none;caret-color:var(--fg)}
.dtbl tr[data-elided-context]{display:none}
.dtbl tr[data-elided-context].show{display:table-row}
.elide-row{background:#161b22;color:var(--muted);cursor:pointer}
.elide-row:hover{background:#21262d;color:var(--accent)}
.elide-row.hidden{display:none}
.elide-row .tx{font-size:11px;text-align:center}
.split-grid{border-top:1px solid var(--border);overflow-x:auto}
.dtbl.split{table-layout:fixed}
.dtbl.split col.c-ln{width:44px}
.dtbl.split col.c-mk{width:0}
.dtbl.split col.c-gut{width:1px}
.dtbl.split td.gut{padding:0;background:var(--border);border:none}
.dtbl.split td.tx{width:auto;overflow-wrap:anywhere;word-break:break-word;white-space:pre-wrap}
.dtbl.split td.half-empty{background:repeating-linear-gradient(45deg,transparent,transparent 6px,rgba(110,118,129,.05) 6px,rgba(110,118,129,.05) 12px)}
.dtbl.split td.del{background:var(--del)}
.dtbl.split td.add{background:var(--add)}
.dtbl.split td.ln.del{box-shadow:inset 3px 0 0 #f85149}
.dtbl.split td.ln.add{box-shadow:inset 3px 0 0 #3fb950}
.dtbl.split td.tx[contenteditable]{outline:none;white-space:pre-wrap}
.tok-keyword{color:#ff7b72}
.tok-string{color:#a5d6ff}
.tok-num{color:#79c0ff}
.tok-comment{color:var(--muted);font-style:italic}
#ctx-menu{position:fixed;z-index:100;background:var(--surface);border:1px solid var(--border);border-radius:8px;padding:4px;min-width:180px;box-shadow:0 8px 24px rgba(0,0,0,.55);display:none}
#ctx-menu button{display:block;width:100%;text-align:left;background:none;border:none;color:var(--fg);padding:6px 10px;border-radius:5px;font-size:12px}
#ctx-menu button:hover{background:var(--sel)}
#ctx-menu hr{border:none;border-top:1px solid var(--border);margin:3px 0}
.menu-item{position:relative}
.menu-item.has-submenu>button::after{content:"\u203A";float:right;color:var(--muted)}
.submenu{display:none;position:absolute;left:100%;top:-4px;background:var(--surface);border:1px solid var(--border);border-radius:8px;padding:4px;min-width:170px;box-shadow:0 8px 24px rgba(0,0,0,.55)}
.menu-item:hover>.submenu,.menu-item:focus-within>.submenu{display:block}
#toast{position:fixed;bottom:20px;right:20px;background:var(--surface);border:1px solid var(--border);border-radius:8px;padding:8px 14px;font-size:12px;opacity:0;transition:opacity .2s;pointer-events:none;z-index:200}
#toast.on{opacity:1}
.conflict-badge{background:#f85149}
.cl-section-head.conflicts{color:#f85149}
.merge-wrap{padding:10px 12px;display:flex;flex-direction:column;gap:12px}
.merge-head{font-size:12px;color:var(--muted)}
.merge-head b{color:var(--fg)}
.merge-legend{display:flex;gap:14px;flex-wrap:wrap;font-size:11px;margin-top:5px}
.merge-legend .cur{color:#3fb950}.merge-legend .oth{color:#58a6ff}.merge-legend .bas{color:var(--muted)}
.merge-chunk{border:1px solid var(--border);border-radius:8px;overflow:hidden}
.merge-chunk.resolved{opacity:.9}
.merge-chunk-bar{display:flex;align-items:center;justify-content:space-between;gap:8px;padding:6px 10px;background:var(--surface);border-bottom:1px solid var(--border);font-size:11px}
.merge-chunk-bar .st-unresolved{color:#d29922;font-weight:600}
.merge-chunk-bar .st-resolved{color:#3fb950;font-weight:600}
.merge-sides{display:grid;grid-template-columns:1fr 1fr 1fr}
.merge-side{border-right:1px solid var(--border);min-width:0}
.merge-side:last-child{border-right:none}
.merge-side.accepted{background:var(--sel)}
.merge-side-head{padding:4px 8px;font-size:10px;font-weight:700;text-transform:uppercase;letter-spacing:.05em;border-bottom:1px solid var(--border);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.merge-side-head.cur{color:#3fb950}.merge-side-head.oth{color:#58a6ff}.merge-side-head.bas{color:var(--muted)}
.merge-side pre,.merge-result pre{margin:0;padding:6px 8px;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;font-size:12px;white-space:pre-wrap;word-break:break-word;overflow-x:auto;tab-size:4}
.merge-side.absent pre{color:var(--muted);font-style:italic}
.merge-actions{display:flex;gap:6px;flex-wrap:wrap;padding:6px 10px;border-top:1px solid var(--border);background:var(--bg)}
.merge-actions button.accepted{border-color:#3fb950;color:#3fb950}
.merge-whole{border:1px solid var(--border);border-radius:8px}
.merge-result{border:1px solid var(--border);border-radius:8px;overflow:hidden}
.merge-result-head{padding:5px 10px;background:var(--surface);border-bottom:1px solid var(--border);font-size:11px;font-weight:600}
.continuous-review-stream{display:flex;flex-direction:column;flex:1;height:100%;min-height:0;background:var(--bg)}
.review-stream-progressive-controls{display:inline-flex;align-items:center;gap:8px;flex-wrap:nowrap;flex-shrink:0;margin-left:auto;color:var(--muted);font-size:11px}
.review-stream-nav-pair{display:inline-flex;flex-shrink:0;border:1px solid var(--border);border-radius:7px;overflow:hidden;background:var(--bg)}
.review-stream-progress-btn{width:28px;height:24px;padding:0;border:0;border-radius:0;background:transparent;font-size:13px;line-height:1;display:inline-flex;align-items:center;justify-content:center;flex:0 0 28px;box-sizing:border-box}
.review-stream-progress-btn+.review-stream-progress-btn{border-left:1px solid var(--border)}
.review-stream-progress-btn:disabled{opacity:.45;cursor:not-allowed}
.review-stream-progress-btn:hover:not(:disabled){background:var(--sel);color:var(--fg)}
.review-stream-progress-btn:focus-visible{outline:1px solid var(--accent);outline-offset:-1px}
.review-stream-main{flex:1;display:flex;flex-direction:column;gap:12px;padding:12px 40px 24px 16px;overflow:auto;min-height:0;background:var(--bg)}
.review-stream-file-section{border:1px solid var(--border);border-radius:10px;padding:10px 12px;background:var(--bg)}
.review-stream-file-section.active-file{border-color:rgba(88,166,255,.55)}
.review-stream-file-section-header{display:flex;align-items:center;justify-content:space-between;gap:8px;margin:0 0 8px;padding:6px 8px;background:#161b22;border:1px solid rgba(48,54,61,.55);border-radius:8px}
.review-stream-file-section-heading{display:flex;flex-direction:row;align-items:center;min-width:0}
.review-stream-file-section-title-line{display:flex;align-items:baseline;gap:6px;min-width:0;overflow:hidden;white-space:nowrap}
.review-stream-file-section-title{font-size:12px;font-weight:600;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;flex-shrink:0}
.review-stream-file-section-sep{font-size:11px;color:var(--muted);flex-shrink:0}
.review-stream-file-section-path-context{font-size:11px;color:var(--muted);font-family:ui-monospace,SFMono-Regular,Consolas,monospace;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;min-width:0}
.review-stream-file-section-meta{display:flex;align-items:center;gap:8px;flex-shrink:0}
.file-context-controls .seg-btn{padding:2px 8px;font-size:10px}
.review-stream-file-stats{display:inline-flex;gap:6px}
.review-stream-stat{font-size:10px;font-weight:700;font-family:ui-monospace,SFMono-Regular,Consolas,monospace;padding:1px 5px;border-radius:999px}
.review-stream-stat-add{background:rgba(63,185,80,.16);color:#3fb950}
.review-stream-stat-del{background:rgba(248,81,73,.16);color:#f85149}
.review-stream-placeholder{color:var(--muted);font-size:12px;padding:6px 2px}
.continuous-review-stream{position:relative}
.change-overview{position:absolute;top:12px;right:5px;bottom:10px;width:8px;border-left:1px solid rgba(125,133,144,.35);pointer-events:none;z-index:2}
.change-overview-marker{position:absolute;left:2px;width:5px;min-height:3px;border-radius:3px;background:var(--accent)}
.change-overview-marker.add{background:#3fb950}
.change-overview-marker.del{background:#f85149}
.change-overview-marker.chg{background:#d29922}
.change-overview-marker.thread{background:#1f6feb;width:7px;left:1px;min-height:4px;z-index:1}
tr.active-hunk{outline:1px solid var(--accent);outline-offset:-1px}
</style>
</head>
<body${historyMode ? ' class="history-mode"' : ""}>
<script type="application/json" id="sd-vdiff-data" data-sd-vdiff-data>${json}</script>
${historyColumnMarkup}${filesColOpen}<nav id="sidebar" data-review-stream-left-pane>
  <div id="ws-head">
    <div id="ws-path" class="ws-path" data-ws-path></div>
    <div id="ws-ref" class="ws-ref" data-ws-ref></div>
  <div id="ws-source" class="ws-source" data-ws-source${sourceMarkup ? "" : " hidden"}>${sourceMarkup}</div>
    <div id="ws-mode" class="ws-mode" data-ws-mode hidden></div>
  </div>
  <div id="file-search-wrap" data-file-search-wrap>
    <input id="file-search" data-file-search type="search" placeholder="Search files" autocomplete="off" spellcheck="false" aria-label="Search files" />
    <div id="ws-completeness" data-review-completeness></div>
  </div>
  <div id="cl-list">
    <div id="cl-section-title" class="cl-section-head">Files</div>
    ${sidebarMarkup}
  </div>
</nav>${filesRailGutterMarkup}
<main id="file-pane" data-file-pane>
  <div id="pane-bar">
    <div class="pane-actions">
      <div class="seg" role="group" aria-label="Context">
        <button data-ctx-mode="changes" class="seg-btn ctx-btn active" title="Show only changed lines">Changes</button>
        <button data-ctx-mode="all" class="seg-btn ctx-btn" title="Show every line of the file">All</button>
      </div>
      <div class="seg" role="group" aria-label="Diff layout">
        <button data-view-mode="unified" class="seg-btn view-btn active">Unified</button>
        <button data-view-mode="split" class="seg-btn view-btn">Split</button>
      </div>
      <button id="refresh-data" class="icon-btn" data-refresh-data title="Refresh diff" aria-label="Refresh diff">
        <svg viewBox="0 0 16 16" width="15" height="15" fill="currentColor" aria-hidden="true"><path d="M1.705 8.005a.75.75 0 0 1 .834.656 5.5 5.5 0 0 0 9.592 2.97l-1.204-1.204a.25.25 0 0 1 .177-.427h3.646a.25.25 0 0 1 .25.25v3.646a.25.25 0 0 1-.427.177l-1.38-1.38A7.002 7.002 0 0 1 1.05 8.84a.75.75 0 0 1 .656-.834Zm6.295-5.5a5.487 5.487 0 0 0-4.131 1.869l1.204 1.204A.25.25 0 0 1 4.896 6H1.25A.25.25 0 0 1 1 5.75V2.104a.25.25 0 0 1 .427-.177l1.38 1.38A7.002 7.002 0 0 1 14.95 7.16a.75.75 0 0 1-1.49.178A5.5 5.5 0 0 0 8 2.505Z"/></svg>
      </button>
      <button id="live-toggle" class="icon-btn" data-live-toggle data-live-default="${liveDefault ? "true" : "false"}" title="Toggle Live reload" aria-label="Toggle Live reload" aria-pressed="false"${live ? "" : " hidden"}>Live</button>
      <span id="live-status" data-live-status data-live-phase="idle"${live ? "" : " hidden"}></span>
      <button id="blame-toggle" class="icon-btn blame-toggle" data-blame-toggle title="Toggle blame gutter" aria-label="Toggle blame gutter" aria-pressed="false" disabled>
        <svg viewBox="0 0 16 16" width="11" height="11" fill="currentColor" aria-hidden="true"><path d="M4 1.5a.5.5 0 0 0-.5.5v12a.5.5 0 0 0 1 0V8h7.5a.5.5 0 0 0 0-1H4.5V2a.5.5 0 0 0-.5-.5Zm8 4.5a1 1 0 1 0 0 2 1 1 0 0 0 0-2Z"/></svg>
      </button>
    </div>
    <div class="review-stream-progressive-controls" data-review-stream-navigation>
      <div class="review-stream-nav-pair" data-review-stream-hunk-nav>
        <button class="review-stream-progress-btn" type="button" data-review-stream-prev-hunk aria-label="Previous hunk" title="Previous hunk">\u2191</button>
        <button class="review-stream-progress-btn" type="button" data-review-stream-next-hunk aria-label="Next hunk" title="Next hunk">\u2193</button>
      </div>
      <div class="review-stream-nav-pair" data-review-stream-line-nav>
        <button class="review-stream-progress-btn" type="button" data-review-stream-prev-line aria-label="Previous line" title="Previous changed line">\u2190</button>
        <button class="review-stream-progress-btn" type="button" data-review-stream-next-line aria-label="Next line" title="Next changed line">\u2192</button>
      </div>
      <div class="review-stream-nav-pair" data-review-stream-thread-nav>
        <button class="review-stream-progress-btn" type="button" data-review-stream-prev-thread aria-label="Previous thread" title="Previous note" disabled>\u2039</button>
        <button class="review-stream-progress-btn" type="button" data-review-stream-next-thread aria-label="Next thread" title="Next note" disabled>\u203A</button>
      </div>
    </div>
  </div>
  <div id="pane-content">${reviewStreamMarkup}</div>
</main>
<div id="ctx-menu"></div>
<div id="toast"></div>
<button type="button" id="thread-badge" title="Open review threads" aria-label="Open review threads">0</button>
<aside id="thread-panel" aria-label="Review threads" hidden>
  <div id="thread-panel-head">
    <h2>Threads</h2>
    <button type="button" id="thread-panel-new" title="New note on active line">New</button>
    <button type="button" id="thread-panel-close" title="Close panel">Close</button>
  </div>
  <div id="thread-filter">
    <label><input type="checkbox" id="thread-show-resolved" /> Show resolved</label>
    <label><input type="checkbox" id="thread-show-abandoned" /> Show abandoned</label>
  </div>
  <ul id="thread-list"></ul>
  <div id="thread-detail">
    <div id="thread-detail-empty">Select a line (Shift+A) or a chip to start a thread.</div>
    <div id="thread-transcript" hidden></div>
    <div id="thread-actions" hidden>
      <button type="button" id="thread-resolve">Resolve</button>
      <button type="button" id="thread-abandon">Abandon</button>
    </div>
    <div id="thread-composer" hidden>
      <textarea id="thread-composer-input" placeholder="Write a note or reply\u2026"></textarea>
      <div class="row">
        <button type="button" id="thread-composer-send">Send</button>
      </div>
    </div>
  </div>
</aside>
<script>
(function(){
var perfEnabled=${perfEnabledLiteral};
var historyMode=${historyModeLiteral};
var liveDefault=${liveDefaultLiteral};
var perfEventBatch=[];
var livePerfUrl=location.protocol.indexOf('http')===0?'/perf'+location.search:'';
var data=[];
var files=[];
var meta={};
var viewMode='unified';
var ctxVisible=false;
var fileCtxVisible={};
var activeFile=null;
var activeHunkEl=null;
var activeEditUnlocked=false;
var reviewScrollSyncPending=false;
var editLocks={};
var expandedContextGroups={};
var selectedFileKeys={};
var fileFilterQuery="";
var treeExpandAll=true;
var expandedTreePaths={};
var dataSignature='';
var refreshInFlight=false;
var loadingIndicatorDepth=0;
var liveEnabled=false;
var livePhase='idle';
var liveError='';
var liveGeneration=0;
// Match server start (liveRevision=0) so the first /live probe is a no-op until
// the FS watch advances the generation.
var liveServerRevision=0;
var livePollTimer=null;
// Measured: 1000ms /live probe while Live is on stays cheap; full /data runs
// only when liveRevision advances.
var LIVE_POLL_MS=1000;
var liveToggleEl=document.getElementById('live-toggle');
var liveStatusEl=document.getElementById('live-status');
var paneContentEl=document.getElementById('pane-content');
var clFilesEl=document.getElementById('cl-files');
var activeEl=null;
var merges=[];
var mergeChunks=[];
var activeMergePath='';
var ACTION_META={
  add:{label:'A',className:'act-add',title:'Added'},
  edit:{label:'M',className:'act-edit',title:'Modified'},
  delete:{label:'D',className:'act-delete',title:'Deleted'},
  rename:{label:'R',className:'act-rename',title:'Renamed'}
};
var liveDataUrl=location.protocol.indexOf('http')===0?'/data'+location.search:'';
var liveSourcesUrl=location.protocol.indexOf('http')===0?'/sources'+location.search:'';
var liveSourceUrl=location.protocol.indexOf('http')===0?'/source'+location.search:'';
var liveLayoutUrl=location.protocol.indexOf('http')===0?'/layout'+location.search:'';
var sourceGen=0;
var activeSourceId='';
var liveActionUrl=location.protocol.indexOf('http')===0?'/action'+location.search:'';
var liveNoteUrl=location.protocol.indexOf('http')===0?'/note'+location.search:'';
var liveFileUrl=location.protocol.indexOf('http')===0?'/file'+location.search:'';
var liveBlameUrl=location.protocol.indexOf('http')===0?'/blame'+location.search:'';
var loadedFiles={};
var inflightFiles={};
var prefetchGen=0;
var displayedFileKey='';
var displayedFileSig='';
var blameEnabled=false;
var blameCache={};
var blameRequestToken=0;
var reviewStreamBlameRequestIds={};
var reviewStreamBlameRequestToken=0;
var blameToggleEl=document.getElementById('blame-toggle');

function clientPerfEvent(name,payload){
  if(!perfEnabled)return;
  perfEventBatch.push({name:name,payload:payload});
  flushPerfBatch();
}

function clientPerfSpan(name,payload){
  if(!perfEnabled)return function(){ };
  var startedAt=Date.now();
  return function(endPayload){
    clientPerfEvent(name,{startMs:startedAt,endMs:Date.now(),durationMs:Date.now()-startedAt,payload:payload,endPayload:endPayload});
  };
}

function flushPerfBatch(){
  if(!perfEnabled||!perfEventBatch.length||!livePerfUrl)return;
  var pending=perfEventBatch.slice();
  perfEventBatch=[];
  fetch(livePerfUrl,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({events:pending}),cache:'no-store'}).catch(function(){});
}
 
function updateBlameToggle(){
  if(!blameToggleEl)return;
  var unavailable=!liveBlameUrl;
  blameToggleEl.disabled=unavailable;
  blameToggleEl.setAttribute('aria-pressed',blameEnabled?'true':'false');
  blameToggleEl.setAttribute('data-blame-state',unavailable?'disabled':(blameEnabled?'enabled':'inactive'));
  blameToggleEl.title=unavailable?'Blame unavailable':(blameEnabled?'Hide blame gutter':'Show blame gutter');
  blameToggleEl.classList.toggle('active',!!blameEnabled && !!liveBlameUrl);
  blameToggleEl.classList.toggle('is-disabled',unavailable);
}

function setData(nextData,opts){
  if(perfEnabled){clientPerfEvent('data-load',{source:'bundle',count:Array.isArray(nextData)?nextData.length:0});}
  var previousKey=activeFile?fileKey(activeFile):'';
  var previousPath=activeFile?String(activeFile.path||''):'';
  var preservedScroll=opts&&opts.preserveActive&&paneContentEl?paneContentEl.scrollTop:0;
  data=Array.isArray(nextData)?nextData:[];
  dataSignature=JSON.stringify(data);
  blameCache={};
  reviewStreamBlameRequestIds={};
  reviewStreamBlameRequestToken=0;
  blameRequestToken++;
  // Each setData means the bundle changed, so drop cached file bodies and any
  // in-flight loads; a newer generation supersedes background prefetches so they
  // never write stale content. The active file re-fetches fresh.
  loadedFiles={};
  inflightFiles={};
  prefetchGen++;
  files=data.filter(function(r){return r.kind==='file';}).sort(compareFilesByPath);
  merges=data.filter(function(r){return r.kind==='merge';});
  mergeChunks=data.filter(function(r){return r.kind==='mergeChunk';});
  meta=data.find(function(r){return r.kind==='meta';})||{};
  renderSidebar();
  renderReviewStream();
  if(opts&&opts.preserveActive&&paneContentEl){
    paneContentEl.scrollTop=preservedScroll;
  }
  prefetchFiles();
  // A merge in progress is the priority surface. Re-show the active conflict
  // across a refresh; if it cleared (fully resolved), fall through to the files.
  if(opts&&opts.preserveActive&&activeMergePath){
    if(merges.find(function(m){return String(m.path)===activeMergePath;})){
      openMerge(activeMergePath,findMergeLink(activeMergePath));
      return;
    }
    activeMergePath='';
  }
  var nextActive=opts&&opts.preserveActive&&previousKey?files.find(function(f){return fileKey(f)===previousKey;}):null;
  if(!nextActive&&opts&&opts.preserveActive&&previousPath){
    nextActive=files.find(function(f){return String(f.path||'')===previousPath;})||null;
  }
  // With no explicitly preserved selection, a merge in progress is the priority
  // surface: the conflicted file is also an opened edit, so without this it would
  // open the legacy diff pane instead of the 3-pane resolver.
  if(!nextActive&&merges.length){
    openMerge(String(merges[0].path),findMergeLink(String(merges[0].path)));
    return;
  }
  if(!nextActive)nextActive=files[0]||null;
  if(nextActive){
    selectOnlyFile(nextActive,findFileLink(nextActive));
    jumpToReviewStreamFile(nextActive,findFileLink(nextActive));
  }else if(merges.length){
    openMerge(String(merges[0].path),findMergeLink(String(merges[0].path)));
  }else{
    activeFile=null;activeEl=null;activeMergePath='';
    document.getElementById('pane-content').innerHTML='<div id="empty">No changed files</div>';
  }
}

function renderHeader(){
  var pathEl=document.getElementById('ws-path');
  var refEl=document.getElementById('ws-ref');
  var sourceEl=document.getElementById('ws-source');
  var modeEl=document.getElementById('ws-mode');
  var root=String(meta.root||'');
  if(pathEl){
    pathEl.textContent=root;
    pathEl.title=root?'Click to copy path':'';
    pathEl.onclick=root?function(){copyGenerated(root);}:null;
  }
  if(!refEl)return;
  refEl.innerHTML='';
  // The git branch in a soda worktree is a detached implementation detail, so we
  // never surface it. The stream is what the user works on; a click copies it.
  var stream=String(meta.stream||'default');
  var s=document.createElement('span');
  s.className='ws-stream';
  s.textContent='stream '+stream;
  s.title='Click to copy stream name';
  s.onclick=function(){copyGenerated(stream);};
  refEl.appendChild(s);
  // Replace the raw file count with colored add/edit/delete tallies.
  var adds=0,edits=0,dels=0,other=0;
  for(var i=0;i<files.length;i++){
    var a=String(files[i].action||'').toLowerCase();
    if(a==='add')adds++;else if(a==='delete')dels++;else if(a==='edit')edits++;else other++;
  }
  var stats=document.createElement('span');stats.className='ws-stats';
  if(adds)stats.appendChild(statSpan('add','+'+adds,adds+' added'));
  if(edits)stats.appendChild(statSpan('edit','~'+edits,edits+' modified'));
  if(dels)stats.appendChild(statSpan('del','-'+dels,dels+' deleted'));
  if(other)stats.appendChild(statSpan('other','\xB1'+other,other+' changed'));
  if(merges.length)stats.appendChild(statSpan('conf','!'+merges.length,merges.length+' conflict'+(merges.length!==1?'s':'')));
  if(stats.childNodes.length){
    refEl.appendChild(document.createTextNode('  \xB7  '));
    refEl.appendChild(stats);
  }
  if(sourceEl){
    var sourceKind=String(meta.sourceKind||meta.previewKind||'');
    var sourceId=String(meta.sourceId||meta.previewStream||meta.previewCommit||'');
    // Do not restate the same stream already shown on the ws-ref line.
    var sourceRedundant=sourceKind==='stream'&&!!sourceId&&sourceId===stream;
    if(sourceKind&&sourceId&&!sourceRedundant){
      var sourceValue=sourceKind==='stream'?'stream: '+sourceId:sourceKind==='commit'?'commit: '+sourceId:sourceKind==='changelist'?'changelist: '+sourceId:sourceId;
      sourceEl.hidden=false;
      sourceEl.innerHTML='<span class="ws-source-label">Resolved source</span><span class="ws-source-value">'+esc(sourceValue)+'</span>';
      sourceEl.title='Resolved source: '+sourceValue;
    }else{
      sourceEl.hidden=true;
      sourceEl.innerHTML='';
      sourceEl.title='';
    }
  }
  if(modeEl){
    if(isStreamPreview()){
      modeEl.hidden=false;
      modeEl.innerHTML='Read-only preview<small>Whole stream from base to tip</small>';
      modeEl.title='Shows the whole stream, not only pending changelists';
    }else{
      modeEl.hidden=true;
      modeEl.innerHTML='';
      modeEl.title='';
    }
  }
}

function isStreamPreview(){
  return String(meta.previewKind||'')==='stream';
}

function statSpan(kind,text,title){
  var el=document.createElement('span');
  el.className='ws-stat ws-stat-'+kind;
  el.textContent=text;
  if(title)el.title=title;
  return el;
}

function compareFilesByPath(a,b){
  var pathCompare=String(a.path||'').replace(/\\\\/g,'/').localeCompare(String(b.path||'').replace(/\\\\/g,'/'));
  if(pathCompare!==0)return pathCompare;
  return String(a.cl||'default').localeCompare(String(b.cl||'default'));
}

function reviewStreamFileName(path){
  path=String(path||'');
  if(!path)return '';
  path=path.replace(/\\\\/g,'/');
  var idx=path.lastIndexOf('/');
  return idx>=0?path.slice(idx+1):path;
}

function reviewStreamFilePathContext(path){
  path=String(path||'');
  if(!path)return '';
  path=path.replace(/\\\\/g,'/');
  var idx=path.lastIndexOf('/');
  return idx>0?path.slice(0,idx):'';
}

function reviewStreamFileAdditions(file){
  if(!file||typeof file!=='object')return null;
  if(typeof file.additions==='number'&&isFinite(file.additions))return file.additions;
  if(typeof file.additions==='string'&&file.additions.trim()!==''){var parsed=Number(file.additions);return isFinite(parsed)?parsed:null;}
  if(file.stats&&typeof file.stats==='object'){
    if(typeof file.stats.additions==='number'&&isFinite(file.stats.additions))return file.stats.additions;
    if(typeof file.stats.additions==='string'&&file.stats.additions.trim()!==''){var parsedStats=Number(file.stats.additions);return isFinite(parsedStats)?parsedStats:null;}
  }
  return null;
}

function reviewStreamFileDeletions(file){
  if(!file||typeof file!=='object')return null;
  if(typeof file.deletions==='number'&&isFinite(file.deletions))return file.deletions;
  if(typeof file.deletions==='string'&&file.deletions.trim()!==''){var parsed=Number(file.deletions);return isFinite(parsed)?parsed:null;}
  if(file.stats&&typeof file.stats==='object'){
    if(typeof file.stats.deletions==='number'&&isFinite(file.stats.deletions))return file.stats.deletions;
    if(typeof file.stats.deletions==='string'&&file.stats.deletions.trim()!==''){var parsedStats=Number(file.stats.deletions);return isFinite(parsedStats)?parsedStats:null;}
  }
  return null;
}

function normalizeTreePath(path){return String(path||'').split(String.fromCharCode(92)).join('/').replace(/^[/]+/, '');}
function buildClientPathTree(fileList){
  function dir(name,path){return {kind:'dir',name:name,path:path,dirs:Object.create(null),files:[],additions:0,deletions:0,fileCount:0};}
  var root=dir('','');
  for(var i=0;i<fileList.length;i++){
    var fi=fileList[i];
    var normalized=normalizeTreePath(fi.path||'');
    var segments=normalized.split('/').filter(Boolean);
    if(!segments.length)continue;
    var cursor=root;
    for(var s=0;s<segments.length-1;s++){
      var seg=segments[s];
      if(!cursor.dirs[seg])cursor.dirs[seg]=dir(seg,cursor.path?cursor.path+'/'+seg:seg);
      cursor=cursor.dirs[seg];
    }
    var leaf=segments[segments.length-1];
    var add=typeof fi.additions==='number'&&isFinite(fi.additions)?fi.additions:(fi.stats&&typeof fi.stats.additions==='number'?fi.stats.additions:0);
    var del=typeof fi.deletions==='number'&&isFinite(fi.deletions)?fi.deletions:(fi.stats&&typeof fi.stats.deletions==='number'?fi.stats.deletions:0);
    cursor.files.push({kind:'file',name:leaf,path:normalized,file:fi,additions:add,deletions:del,fileCount:1});
  }
  function freeze(node){
    var childDirs=Object.keys(node.dirs).map(function(k){return freeze(node.dirs[k]);});
    var childFiles=node.files.slice();
    var children=childDirs.concat(childFiles).sort(function(a,b){
      var n=a.name.localeCompare(b.name);
      if(n!==0)return n;
      if(a.kind!==b.kind)return a.kind==='dir'?-1:1;
      if(a.kind==='file'&&b.kind==='file')return String(a.file.cl||'default').localeCompare(String(b.file.cl||'default'));
      return 0;
    });
    var additions=0,deletions=0,fileCount=0;
    for(var c=0;c<children.length;c++){additions+=children[c].additions;deletions+=children[c].deletions;fileCount+=children[c].fileCount;}
    return {kind:'dir',name:node.name,path:node.path,children:children,additions:additions,deletions:deletions,fileCount:fileCount};
  }
  return freeze(root);
}
function filterClientPathTree(root,query){
  function walk(node){
    if(node.kind==='file')return fileMatchesQuery(node.file,query)?node:null;
    var kids=[];
    for(var i=0;i<node.children.length;i++){var k=walk(node.children[i]);if(k)kids.push(k);}
    if(!kids.length)return null;
    var additions=0,deletions=0,fileCount=0;
    for(var j=0;j<kids.length;j++){additions+=kids[j].additions;deletions+=kids[j].deletions;fileCount+=kids[j].fileCount;}
    return {kind:'dir',name:node.name,path:node.path,children:kids,additions:additions,deletions:deletions,fileCount:fileCount};
  }
  var filtered=walk(root);
  return filtered&&filtered.kind==='dir'?filtered:{kind:'dir',name:'',path:'',children:[],additions:0,deletions:0,fileCount:0};
}
function flattenClientPathTree(root){
  var rows=[];
  function expanded(path){if(treeExpandAll)return true;return !!expandedTreePaths[path];}
  function walk(node,depth){
    if(node.kind==='file'){rows.push({kind:'file',depth:depth,node:node});return;}
    var isOpen=expanded(node.path);
    rows.push({kind:'dir',depth:depth,node:node,expanded:isOpen});
    if(!isOpen)return;
    for(var i=0;i<node.children.length;i++)walk(node.children[i],depth+1);
  }
  for(var i=0;i<root.children.length;i++)walk(root.children[i],0);
  return rows;
}
function ensureTreeExpansionSeed(root){
  if(!treeExpandAll)return;
  function visit(node){if(node.kind!=='dir')return;expandedTreePaths[node.path]=true;for(var i=0;i<node.children.length;i++)visit(node.children[i]);}
  visit(root);
}
function toggleTreeDir(path){
  treeExpandAll=false;
  if(expandedTreePaths[path])delete expandedTreePaths[path]; else expandedTreePaths[path]=true;
  renderSidebar();
}
function isAnonymousCl(cl){
  var name=String(cl||'default').trim()||'default';
  if(name==='default')return true;
  var stream=String(meta.stream||'');
  if(stream&&name===stream)return true;
  if(String(meta.previewKind||'')==='stream'){
    var preview=String(meta.previewStream||stream||'');
    if(preview&&name===preview)return true;
  }
  return false;
}
function appendSidebarTreeRows(parent,sourceFiles){
  var root=buildClientPathTree(sourceFiles);
  ensureTreeExpansionSeed(root);
  var filtered=filterClientPathTree(root,fileFilterQuery);
  var flat=flattenClientPathTree(filtered);
  for(var r=0;r<flat.length;r++){
    var row=flat[r];
    var depthPad=Math.max(0,row.depth)*12;
    if(row.kind==='dir'){
      var d=document.createElement('div');
      d.className='tree-dir';
      d.setAttribute('data-tree-dir','');
      d.setAttribute('data-tree-path',row.node.path);
      d.setAttribute('data-expanded',row.expanded?'true':'false');
      d.style.paddingLeft=(12+depthPad)+'px';
      var twist=document.createElement('span');twist.className='tree-dir-twist';twist.textContent=row.expanded?'\u25BE':'\u25B8';
      var dname=document.createElement('span');dname.className='tree-dir-name';dname.textContent=row.node.name||'/';
      d.appendChild(twist);d.appendChild(dname);
      if(row.node.additions||row.node.deletions){
        var ds=document.createElement('span');ds.className='tree-dir-stats';
        var da=document.createElement('span');da.className='tree-stat-add';da.textContent='+'+row.node.additions;
        var dd=document.createElement('span');dd.className='tree-stat-del';dd.textContent='-'+row.node.deletions;
        ds.appendChild(da);ds.appendChild(dd);d.appendChild(ds);
      }
      (function(path){d.addEventListener('click',function(e){e.preventDefault();toggleTreeDir(path);});})(row.node.path);
      parent.appendChild(d);
      continue;
    }
    var fi=row.node.file;
    var action=actionMeta(fi.action);
    var pathText=String(fi.path||'');
    var fileNameText=reviewStreamFileName(pathText);
    var cl=String(fi.cl||'default');
    var a=document.createElement('div');
    a.className='cl-file';
    a.setAttribute('data-review-stream-file-row','');
    a.setAttribute('data-review-stream-file-name',fileNameText);
    a.setAttribute('data-review-stream-file-path',pathText);
    a.setAttribute('data-review-stream-file-path-context',reviewStreamFilePathContext(pathText));
    a.setAttribute('data-review-stream-file-cl',cl);
    a.setAttribute('data-review-stream-file-key',fileKey(fi));
    a.setAttribute('data-cl-file',pathText);
    a.setAttribute('data-cl',cl);
    a.setAttribute('data-file-action',String(fi.action||''));
    a.title=action.title+': '+pathText;
    a.style.paddingLeft=(14+depthPad)+'px';
    var rowMeta=document.createElement('span');rowMeta.className='file-row-meta';
    var nameEl=document.createElement('span');nameEl.className='file-name';nameEl.textContent=fileNameText;rowMeta.appendChild(nameEl);
    if(row.node.additions||row.node.deletions){
      var fsEl=document.createElement('span');fsEl.className='file-tree-stats';
      var fa=document.createElement('span');fa.className='tree-stat-add';fa.textContent='+'+row.node.additions;
      var fd=document.createElement('span');fd.className='tree-stat-del';fd.textContent='-'+row.node.deletions;
      fsEl.appendChild(fa);fsEl.appendChild(fd);rowMeta.appendChild(fsEl);
    }
    var badge=document.createElement('span');badge.className='file-action '+action.className;badge.textContent=action.label;badge.setAttribute('aria-label',action.title);
    a.appendChild(rowMeta);a.appendChild(badge);
    (function(f,el){el.addEventListener('click',function(e){if(e.metaKey||e.ctrlKey){toggleSelectedFile(f,el);}else{selectOnlyFile(f,el);}jumpToReviewStreamFile(f,el);});})(fi,a);
    if(selectedFileKeys[fileKey(fi)])a.classList.add('selected');
    if(activeFile&&fileKey(activeFile)===fileKey(fi))a.classList.add('active');
    parent.appendChild(a);
  }
}
function renderSidebar(){
  var validKeys={};
  for(var i=0;i<files.length;i++)validKeys[fileKey(files[i])]=true;
  for(var selectedKey in selectedFileKeys){if(!validKeys[selectedKey])delete selectedFileKeys[selectedKey];}
  renderHeader();
  var sectionTitle=document.getElementById('cl-section-title');
  if(sectionTitle)sectionTitle.textContent='Files';
  clFilesEl.innerHTML='';
  var anonymous=[];
  var named={};
  var namedOrder=[];
  for(var i=0;i<files.length;i++){
    var f=files[i];
    var clName=String(f.cl||'default');
    if(isAnonymousCl(clName)){anonymous.push(f);continue;}
    if(!named[clName]){named[clName]=[];namedOrder.push(clName);}
    named[clName].push(f);
  }
  namedOrder.sort(function(a,b){return a<b?-1:a>b?1:0;});
  if(!namedOrder.length){
    appendSidebarTreeRows(clFilesEl,files);
  }else{
    if(anonymous.length)appendSidebarTreeRows(clFilesEl,anonymous);
    for(var n=0;n<namedOrder.length;n++){
      var groupCl=namedOrder[n];
      var group=document.createElement('div');
      group.className='cl-group';
      group.setAttribute('data-cl-group',groupCl);
      var head=document.createElement('div');
      head.className='cl-group-head';
      head.setAttribute('data-cl-name',groupCl);
      var label=document.createElement('span');
      label.className='cl-group-name';
      label.textContent=groupCl;
      head.appendChild(label);
      var body=document.createElement('div');
      body.className='cl-group-body';
      appendSidebarTreeRows(body,named[groupCl]);
      group.appendChild(head);
      group.appendChild(body);
      clFilesEl.appendChild(group);
    }
  }
  renderConflictSection();
  updateReviewCompleteness();
}

function renderReviewStream(){
  var content=document.getElementById('pane-content');
  if(!content)return;
  content.innerHTML='';
  activeHunkEl=null;
  if(!files.length){
    content.innerHTML='<div id="empty">No changed files</div>';
    return;
  }
  var wrap=document.createElement('div');
  wrap.className='continuous-review-stream';
  wrap.setAttribute('data-review-stream','');
  var main=document.createElement('div');
  main.className='review-stream-main';
  for(var j=0;j<files.length;j++){
    var sectionFile=files[j];
    var pathText=String(sectionFile.path||'');
    var fileNameText=reviewStreamFileName(pathText);
    var pathContextText=reviewStreamFilePathContext(pathText);
    var additions=reviewStreamFileAdditions(sectionFile);
    var deletions=reviewStreamFileDeletions(sectionFile);
    var section=document.createElement('section');
    section.className='review-stream-file-section';
    section.setAttribute('data-review-stream-jump-target','');
    section.setAttribute('data-review-stream-section-target','');
    section.setAttribute('data-review-stream-file-name',fileNameText);
    section.setAttribute('data-review-stream-file-path',pathText);
    section.setAttribute('data-review-stream-file-path-context',pathContextText);
    section.setAttribute('data-review-stream-file-cl',String(sectionFile.cl||'default'));
    section.setAttribute('data-review-stream-file-key',fileKey(sectionFile));
    if(activeFile&&fileKey(activeFile)===fileKey(sectionFile))section.classList.add('active-file');
    section.id='review-stream-'+encodeURIComponent(String(sectionFile.cl||'default'))+'-'+encodeURIComponent(pathText);
    var header=document.createElement('div');
    header.className='review-stream-file-section-header';
    header.setAttribute('data-review-stream-file-header','');
    header.setAttribute('data-review-stream-file-action',String(sectionFile.action||'edit'));
    var heading=document.createElement('div');
    heading.className='review-stream-file-section-heading';
    heading.title=pathText;
    var titleLine=document.createElement('div');
    titleLine.className='review-stream-file-section-title-line';
    var title=document.createElement('span');
    title.className='review-stream-file-section-title';
    title.textContent=fileNameText;
    titleLine.appendChild(title);
    if(pathContextText){
      var sep=document.createElement('span');
      sep.className='review-stream-file-section-sep';
      sep.setAttribute('aria-hidden','true');
      sep.textContent='\xB7';
      var pathContextEl=document.createElement('span');
      pathContextEl.className='review-stream-file-section-path-context';
      pathContextEl.textContent=pathContextText;
      titleLine.appendChild(sep);
      titleLine.appendChild(pathContextEl);
    }
    heading.appendChild(titleLine);
    var meta=document.createElement('div');
    meta.className='review-stream-file-section-meta';
    meta.appendChild(renderFileEditLock(sectionFile));
    meta.appendChild(renderFileContextControls(sectionFile));
    if(additions!==null||deletions!==null){
      var stats=document.createElement('div');
      stats.className='review-stream-file-stats';
      if(additions!==null){
        var addStat=document.createElement('span');
        addStat.className='review-stream-stat review-stream-stat-add';
        addStat.textContent='+'+additions;
        stats.appendChild(addStat);
      }
      if(deletions!==null){
        var delStat=document.createElement('span');
        delStat.className='review-stream-stat review-stream-stat-del';
        delStat.textContent='-'+deletions;
        stats.appendChild(delStat);
      }
      meta.appendChild(stats);
    }
    header.appendChild(heading);header.appendChild(meta);
    var body=document.createElement('div');
    body.className='review-stream-file-section-body';
    section.appendChild(header);section.appendChild(body);
    main.appendChild(section);
    hydrateReviewStreamSection(sectionFile,body,section);
  }
  main.addEventListener('scroll',function(){
    if(reviewScrollSyncPending)return;
    reviewScrollSyncPending=true;
    requestAnimationFrame(function(){
      reviewScrollSyncPending=false;
      syncActiveReviewStreamFile();
      updateChangeOverview();
    });
  });
  var overview=document.createElement('div');
  overview.className='change-overview';
  overview.setAttribute('data-change-overview','scrollbar');
  wrap.appendChild(main);
  wrap.appendChild(overview);
  content.appendChild(wrap);
  applyCtxVisibility();
  requestAnimationFrame(updateChangeOverview);
}

function hydrateReviewStreamSection(f,bodyEl,sectionEl){
  var key=fileKey(f);
  var record=resolveFileRecord(f);
  if(record&&recordHasBody(record)){
    renderReviewStreamSectionBody(bodyEl,record);
    return;
  }
  bodyEl.innerHTML='<div class="review-stream-placeholder" data-review-stream-hydration="deferred">Loading '+esc(String(f.path||''))+'\u2026</div>';
  if(!liveFileUrl){
    renderReviewStreamSectionBody(bodyEl,f);
    return;
  }
  ensureFileLoaded(f)
    .then(function(){
      if(!sectionEl||!sectionEl.isConnected)return;
      var rec=loadedFiles[key]||f;
      if(rec&&recordHasBody(rec)){
        renderReviewStreamSectionBody(bodyEl,rec);
      }
    })
    .then(null,function(){
      if(!sectionEl||!sectionEl.isConnected)return;
      bodyEl.innerHTML='<div class="review-stream-placeholder" data-review-stream-hydration="deferred">Could not load '+esc(String(f.path||''))+'</div>';
    });
}

function ensureBlameSideForReviewStreamSection(f,bodyEl,sectionEl,side){
  var currentF=resolveFileRecord(f)||f;
  var sig=recordBodySig(currentF);
  var cacheKey=buildBlameCacheKey(currentF,sig,side);
  if(blameCache[cacheKey])return;
  blameCache[cacheKey]={state:'loading',entries:[]};
  var token=++reviewStreamBlameRequestToken;
  reviewStreamBlameRequestIds[cacheKey]=token;
  fetch(liveBlameUrl+'&path='+encodeURIComponent(String(currentF.path||''))+'&cl='+encodeURIComponent(String(currentF.cl||'default'))+'&side='+encodeURIComponent(side),{cache:'no-store'})
    .then(function(res){if(!res.ok)throw new Error('blame failed');return res.json();})
    .then(function(payload){
      if(guardBlameResponse(token,currentF,sig,sectionEl,cacheKey)){
        blameCache[cacheKey]=normalizeBlamePayload(payload);
        if(sectionEl&&sectionEl.isConnected&&bodyEl){renderReviewStreamSectionBody(bodyEl,currentF);} 
      }
    })
    .catch(function(){
      if(guardBlameResponse(token,currentF,sig,sectionEl,cacheKey)){
        blameCache[cacheKey]={state:'failed',entries:[]};
        if(sectionEl&&sectionEl.isConnected&&bodyEl){renderReviewStreamSectionBody(bodyEl,currentF);} 
      }
    });
}

function ensureBlameForReviewStreamSection(f,bodyEl,sectionEl){
  if(!liveBlameUrl||!blameEnabled||!f||activeMergePath||viewMode==='split')return;
  ensureBlameSideForReviewStreamSection(f,bodyEl,sectionEl,'target');
  if(needsOldSideBlame(f)){ensureBlameSideForReviewStreamSection(f,bodyEl,sectionEl,'old');}
}

function renderReviewStreamSectionBody(bodyEl,f){
  bodyEl.innerHTML='';
  var lang=detectLang(String(f.path||''));
  var blameData=null;
  if(blameEnabled&&liveBlameUrl&&!activeMergePath&&viewMode!=='split'){
    blameData=getCachedBlameData(f);
  }
  if(viewMode==='split'){
    bodyEl.appendChild(renderSplit(f,lang));
  }else{
    bodyEl.appendChild(renderUnified(f,lang,blameData));
  }
  applyCtxVisibility();
  paintThreadChips();
  requestAnimationFrame(updateChangeOverview);
  if(blameEnabled&&liveBlameUrl&&!activeMergePath&&viewMode!=='split'){
    ensureBlameForReviewStreamSection(f,bodyEl,bodyEl.closest('.review-stream-file-section'));
  }
}

function jumpToReviewStreamFile(f,link){
  activeMergePath='';
  if(activeEl&&activeEl!==link)activeEl.classList.remove('active');
  activeFile=f;
  activeEl=link||findFileLink(f);
  blameRequestToken++;
  activeEditUnlocked=isRecordEditUnlocked(f);
  expandedContextGroups={};
  updateActiveReviewStreamSelection();
  var section=document.getElementById('review-stream-'+encodeURIComponent(String(f.cl||'default'))+'-'+encodeURIComponent(String(f.path||'')));
  if(!section){
    renderReviewStream();
    section=document.getElementById('review-stream-'+encodeURIComponent(String(f.cl||'default'))+'-'+encodeURIComponent(String(f.path||'')));
  }
  if(section)scrollReviewStreamTo(section,'start');
}

function renderConflictSection(){
  if(!merges.length)return;
  var group=document.createElement('div');
  var head=document.createElement('div');
  head.className='cl-section-head conflicts';
  head.textContent='Conflicts';
  group.appendChild(head);
  merges.forEach(function(m){
    var total=Number(m.total||0),unresolved=Number(m.unresolved||0);
    var a=document.createElement('div');
    a.className='cl-file';
    a.setAttribute('data-merge-file',String(m.path));
    a.title='Conflict: '+String(m.path)+' ('+(total-unresolved)+'/'+total+' chunks resolved)';
    var pathEl=document.createElement('span');
    pathEl.className='file-path';
    pathEl.textContent=String(m.path)+' ('+(total-unresolved)+'/'+total+')';
    var badge=document.createElement('span');
    badge.className='file-action conflict-badge';
    badge.textContent='C';
    badge.setAttribute('aria-label','Conflict');
    a.appendChild(pathEl);a.appendChild(badge);
    (function(mm,el){el.addEventListener('click',function(){openMerge(String(mm.path),el);});})(m,a);
    if(activeMergePath===String(m.path))a.classList.add('active');
    group.appendChild(a);
  });
  clFilesEl.appendChild(group);
}

function actionMeta(value){
  return ACTION_META[String(value||'').toLowerCase()]||{label:'?',className:'act-other',title:'Changed'};
}

function selectOnlyFile(f,el){
  selectedFileKeys={};
  selectedFileKeys[fileKey(f)]=true;
  syncFileSelectionClasses();
  if(el)el.classList.add('selected');
}

function toggleSelectedFile(f,el){
  var key=fileKey(f);
  selectedFileKeys[key]=!selectedFileKeys[key];
  if(!selectedFileKeys[key])delete selectedFileKeys[key];
  syncFileSelectionClasses();
  if(el&&selectedFileKeys[key])el.classList.add('selected');
}

function syncFileSelectionClasses(){
  var nodes=clFilesEl.querySelectorAll('.cl-file');
  for(var i=0;i<nodes.length;i++){
    var f=fileFromElement(nodes[i]);
    if(f&&selectedFileKeys[fileKey(f)])nodes[i].classList.add('selected');
    else nodes[i].classList.remove('selected');
  }
}

function normalizeFileQuery(query){
  return String(query||"").trim().toLowerCase();
}

function fileMatchesQuery(file,query){
  var needle=normalizeFileQuery(query);
  if(!needle)return true;
  var haystacks=[
    String(file&&file.path||""),
    reviewStreamFileName(file&&file.path||""),
    reviewStreamFilePathContext(file&&file.path||""),
    String(file&&file.cl||"default"),
    String(file&&file.action||""),
    fileKey(file||{})
  ];
  for(var i=0;i<haystacks.length;i++){
    if(haystacks[i].toLowerCase().indexOf(needle)>=0)return true;
  }
  return false;
}

function formatReviewCompleteness(position,total){
  var safeTotal=Math.max(0,Math.floor(total||0));
  if(safeTotal<=0)return "0 of 0 changed files";
  var safePosition=Math.min(safeTotal,Math.max(1,Math.floor(position||1)));
  return safePosition+" of "+safeTotal+" changed files";
}

function formatUnmodifiedGapLabel(count){
  var safe=Math.max(0,Math.floor(count||0));
  return safe+" unmodified line"+(safe===1?"":"s");
}

function stepFileSelection(index,total,delta){
  var safeTotal=Math.max(0,Math.floor(total||0));
  if(safeTotal<=0)return 0;
  var start=Math.floor(index||0);
  var step=Math.floor(delta||0);
  return ((start+step)%safeTotal+safeTotal)%safeTotal;
}

function visibleFilesForNav(){
  if(!normalizeFileQuery(fileFilterQuery))return files.slice();
  return files.filter(function(f){return fileMatchesQuery(f,fileFilterQuery);});
}

function applyFileFilter(){
  // Path tree is rebuilt from fileFilterQuery in renderSidebar.
  if(clFilesEl)renderSidebar();
}

function updateReviewCompleteness(){
  var el=document.getElementById("ws-completeness");
  if(!el)return;
  var visible=visibleFilesForNav();
  var pos=0;
  if(activeFile){
    var key=fileKey(activeFile);
    for(var i=0;i<visible.length;i++){
      if(fileKey(visible[i])===key){pos=i+1;break;}
    }
  }
  if(!pos&&visible.length)pos=1;
  var total=files.length;
  var label=formatReviewCompleteness(pos,total);
  if(normalizeFileQuery(fileFilterQuery)&&visible.length!==total){
    label=label+" \xB7 showing "+visible.length;
  }
  el.textContent=label;
}

function selectedFiles(){
  return files.filter(function(f){return selectedFileKeys[fileKey(f)];});
}

function fileFromElement(el){
  var path=el.getAttribute('data-cl-file');
  var cl=el.getAttribute('data-cl')||'default';
  return files.find(function(f){return String(f.path)===path&&String(f.cl||'default')===cl;})||null;
}

function findFileLink(f){
  var nodes=document.querySelectorAll('.cl-file, .review-stream-file-row');
  for(var i=0;i<nodes.length;i++){
    if(nodes[i].getAttribute('data-cl-file')===String(f.path)&&nodes[i].getAttribute('data-cl')===String(f.cl||'default'))return nodes[i];
    if(nodes[i].getAttribute('data-review-stream-file-path')===String(f.path)&&nodes[i].getAttribute('data-review-stream-file-cl')===String(f.cl||'default'))return nodes[i];
  }
  return null;
}

function updateActiveReviewStreamSelection(){
  var activeKey=activeFile?fileKey(activeFile):'';
  var fileNodes=clFilesEl.querySelectorAll('.cl-file');
  for(var i=0;i<fileNodes.length;i++){
    var file=fileFromElement(fileNodes[i]);
    if(file&&fileKey(file)===activeKey)fileNodes[i].classList.add('active');
    else fileNodes[i].classList.remove('active');
  }
  var sections=document.querySelectorAll('.review-stream-file-section');
  for(var j=0;j<sections.length;j++){
    if(activeKey&&sections[j].getAttribute('data-review-stream-file-key')===activeKey)sections[j].classList.add('active-file');
    else sections[j].classList.remove('active-file');
  }
}

function syncActiveReviewStreamFile(){
  if(activeMergePath)return;
  var main=document.querySelector('.review-stream-main');
  if(!main)return;
  var mainRect=main.getBoundingClientRect();
  var focusY=mainRect.top+Math.min(96,Math.max(0,main.clientHeight/3));
  var sections=main.querySelectorAll('.review-stream-file-section');
  var focusedSection=null;
  for(var i=0;i<sections.length;i++){
    var rect=sections[i].getBoundingClientRect();
    if(rect.top<=focusY&&rect.bottom>focusY){focusedSection=sections[i];break;}
  }
  if(!focusedSection){
    for(var j=0;j<sections.length;j++){
      if(sections[j].getBoundingClientRect().bottom>focusY){focusedSection=sections[j];break;}
    }
  }
  if(!focusedSection)return;
  var path=focusedSection.getAttribute('data-review-stream-file-path')||'';
  var cl=focusedSection.getAttribute('data-review-stream-file-cl')||'default';
  var f=files.find(function(file){return String(file.path||'')===path&&String(file.cl||'default')===cl;})||null;
  if(!f||(activeFile&&fileKey(activeFile)===fileKey(f)))return;
  activeFile=f;
  activeEl=findFileLink(f);
  activeEditUnlocked=isRecordEditUnlocked(f);
  updateActiveReviewStreamSelection();
  if(activeEl&&typeof activeEl.scrollIntoView==='function'){
    activeEl.scrollIntoView({block:'nearest',inline:'nearest'});
  }
}

function showFile(f,link){
  activeMergePath='';
  if(activeEl&&activeEl!==link)activeEl.classList.remove('active');
  activeEl=link;activeFile=f;
  blameRequestToken++;
  if(link)link.classList.add('active');
  activeEditUnlocked=isRecordEditUnlocked(f);
  expandedContextGroups={};
  renderReviewStream();
  var section=document.getElementById('review-stream-'+encodeURIComponent(String(f.cl||'default'))+'-'+encodeURIComponent(String(f.path||'')));
  if(section)scrollReviewStreamTo(section,'start');
  updateReviewCompleteness();
}

function bindReviewStreamNavigation(){
  var root=document.querySelector('[data-review-stream-navigation]');
  if(!root||root.getAttribute('data-review-stream-nav-bound')==='1')return;
  root.setAttribute('data-review-stream-nav-bound','1');
  var prevHunk=root.querySelector('[data-review-stream-prev-hunk]');
  var nextHunk=root.querySelector('[data-review-stream-next-hunk]');
  var prevLine=root.querySelector('[data-review-stream-prev-line]');
  var nextLine=root.querySelector('[data-review-stream-next-line]');
  var prevThread=root.querySelector('[data-review-stream-prev-thread]');
  var nextThread=root.querySelector('[data-review-stream-next-thread]');
  if(prevHunk)prevHunk.addEventListener('click',function(){navigateReviewStreamHunk(-1);});
  if(nextHunk)nextHunk.addEventListener('click',function(){navigateReviewStreamHunk(1);});
  if(prevLine)prevLine.addEventListener('click',function(){navigateReviewStreamLine(-1);});
  if(nextLine)nextLine.addEventListener('click',function(){navigateReviewStreamLine(1);});
  if(prevThread)prevThread.addEventListener('click',function(){navigateReviewThread(-1);});
  if(nextThread)nextThread.addEventListener('click',function(){navigateReviewThread(1);});
}

function renderFileContextControls(f){
  var key=fileKey(f);
  var visible=fileCtxVisible[key]===undefined?ctxVisible:!!fileCtxVisible[key];
  var controls=document.createElement('div');
  controls.className='seg file-context-controls';
  controls.setAttribute('role','group');
  controls.setAttribute('aria-label','Context for '+String(f.path||''));
  controls.setAttribute('data-file-context-controls','');
  controls.setAttribute('data-review-stream-file-key',key);
  controls.appendChild(fileContextButton(key,'changes','Changes',!visible));
  controls.appendChild(fileContextButton(key,'all','All',visible));
  return controls;
}

function fileContextButton(key,mode,label,active){
  var btn=document.createElement('button');
  btn.className='seg-btn file-ctx-btn'+(active?' active':'');
  btn.type='button';
  btn.setAttribute('data-file-ctx-mode',mode);
  btn.setAttribute('data-review-stream-file-key',key);
  btn.textContent=label;
  btn.addEventListener('click',function(){
    fileCtxVisible[key]=mode==='all';
    applyCtxVisibility();
  });
  return btn;
}

function listReviewStreamChangedRows(){
  return Array.prototype.slice.call(document.querySelectorAll('#pane-content .review-stream-file-section [data-context-menu]'));
}

function listReviewStreamHunkStarts(){
  // A hunk start is the first changed row in a contiguous run (previous sibling is not changed).
  var rows=listReviewStreamChangedRows();
  var starts=[];
  for(var i=0;i<rows.length;i++){
    var row=rows[i];
    var prev=row.previousElementSibling;
    if(prev&&prev.hasAttribute&&prev.hasAttribute('data-context-menu'))continue;
    starts.push(row);
  }
  return starts;
}

function indexNearActiveChangedRow(rows){
  if(!rows.length)return -1;
  var idx=activeHunkEl?rows.indexOf(activeHunkEl):-1;
  if(idx>=0)return idx;
  // Hunk-start lists omit mid-hunk lines: walk back to the contiguous run start.
  if(activeHunkEl){
    var cursor=activeHunkEl;
    while(cursor&&cursor.previousElementSibling&&cursor.previousElementSibling.hasAttribute&&cursor.previousElementSibling.hasAttribute('data-context-menu')){
      cursor=cursor.previousElementSibling;
    }
    idx=rows.indexOf(cursor);
    if(idx>=0)return idx;
  }
  if(activeFile){
    var activeKey=fileKey(activeFile);
    for(var j=0;j<rows.length;j++){
      var section=rows[j].closest('.review-stream-file-section');
      if(section&&section.getAttribute('data-review-stream-file-key')===activeKey)return j;
    }
  }
  return -1;
}

function navigateReviewStreamHunk(delta){
  var hunks=listReviewStreamHunkStarts();
  if(!hunks.length)return;
  var idx=indexNearActiveChangedRow(hunks);
  // From mid-hunk, up lands on the current hunk start before leaving the run.
  if(delta<0&&idx>=0&&activeHunkEl&&hunks[idx]!==activeHunkEl){
    activateReviewStreamHunk(hunks[idx]);
    return;
  }
  var nextIndex=idx<0?(delta>0?0:hunks.length-1):(idx+delta+hunks.length)%hunks.length;
  activateReviewStreamHunk(hunks[nextIndex]);
}

function navigateReviewStreamLine(delta){
  var lines=listReviewStreamChangedRows();
  if(!lines.length)return;
  var idx=activeHunkEl?lines.indexOf(activeHunkEl):-1;
  if(idx<0&&activeFile){
    var activeKey=fileKey(activeFile);
    for(var i=0;i<lines.length;i++){
      var section=lines[i].closest('.review-stream-file-section');
      if(section&&section.getAttribute('data-review-stream-file-key')===activeKey){idx=i;break;}
    }
  }
  var nextIndex=idx<0?(delta>0?0:lines.length-1):(idx+delta+lines.length)%lines.length;
  activateReviewStreamHunk(lines[nextIndex]);
}

function findReviewThreadRow(file,line){
  var wantFile=String(file||'');
  var wantLine=String(line||'');
  if(!wantFile||!wantLine)return null;
  var rows=document.querySelectorAll('tr[data-file][data-work-line],tr[data-file][data-line]');
  for(var r=0;r<rows.length;r++){
    var row=rows[r];
    if(String(row.getAttribute('data-file')||'')!==wantFile)continue;
    var rowLine=row.getAttribute('data-work-line')||row.getAttribute('data-line')||'';
    if(String(rowLine)===wantLine)return row;
  }
  return null;
}

function listThreadRows(){
  var rows=[];
  var seen={};
  for(var i=0;i<reviewThreads.length;i++){
    var t=reviewThreads[i];
    if(!threadVisible(t))continue;
    var file=t.anchor&&t.anchor.file?String(t.anchor.file):'';
    var line=t.anchor&&t.anchor.line!=null?String(t.anchor.line):'';
    var key=file+'\\0'+line;
    if(!file||!line||seen[key])continue;
    seen[key]=1;
    var row=findReviewThreadRow(file,line);
    if(row)rows.push(row);
  }
  return rows;
}

function navigateReviewThread(dir){
  var rows=listThreadRows();
  if(!rows.length)return;
  var idx=activeHunkEl?rows.indexOf(activeHunkEl):-1;
  if(idx<0&&activeHunkEl){
    for(var i=0;i<rows.length;i++){
      if(rows[i]===activeHunkEl||rows[i].contains(activeHunkEl)||activeHunkEl.contains(rows[i])){idx=i;break;}
    }
  }
  var nextIndex=idx<0?(dir>0?0:rows.length-1):(idx+dir+rows.length)%rows.length;
  activateReviewStreamHunk(rows[nextIndex]);
}

function activateReviewStreamHunk(row){
  if(activeHunkEl&&activeHunkEl!==row)activeHunkEl.classList.remove('active-hunk');
  activeHunkEl=row;
  row.classList.add('active-hunk');
  var section=row.closest('.review-stream-file-section');
  if(section){
    var path=section.getAttribute('data-review-stream-file-path')||'';
    var cl=section.getAttribute('data-review-stream-file-cl')||'default';
    var file=files.find(function(f){return String(f.path||'')===path&&String(f.cl||'default')===cl;})||null;
    if(file){
      activeFile=file;
      activeEl=findFileLink(file);
      activeEditUnlocked=isRecordEditUnlocked(file);
      selectOnlyFile(file,activeEl);
      updateActiveReviewStreamSelection();
    }
  }
  scrollReviewStreamTo(row,'center');
}

function scrollReviewStreamTo(target,block){
  var main=document.querySelector('.review-stream-main');
  if(!main||!target)return;
  var mainRect=main.getBoundingClientRect();
  var targetRect=target.getBoundingClientRect();
  var targetTop=(targetRect.top-mainRect.top)+main.scrollTop;
  if(block==='center')targetTop=targetTop-(main.clientHeight/2)+(targetRect.height/2);
  main.scrollTo({top:targetTop,behavior:'smooth'});
  requestAnimationFrame(updateChangeOverview);
}

// A record is renderable when it carries its own body (static export, committed
// or stream preview, already-fetched live file). A manifest row carries only
// path/cl/action, so it resolves to a cached fetched record or nothing.
function recordHasBody(f){
  return !!(f&&((typeof f.diff==='string'&&f.diff!=='')||typeof f.oldContent==='string'||typeof f.newContent==='string'));
}

function resolveFileRecord(f){
  if(recordHasBody(f))return f;
  var cached=loadedFiles[fileKey(f)];
  return cached&&recordHasBody(cached)?cached:null;
}

// The rendered body depends only on these fields, so identical values mean the
// pane is already correct and must not be torn down. Used to keep a refresh from
// resetting scroll when the active file's content has not changed.
function recordBodySig(f){
  return String(f.diff||'')+'\0'+String(f.oldContent||'')+'\0'+String(f.newContent||'');
}

function setLoadingIndicator(active){
  loadingIndicatorDepth=Math.max(0,loadingIndicatorDepth+(active?1:-1));
  var refreshBtn=document.getElementById('refresh-data');
  var busy=refreshInFlight||loadingIndicatorDepth>0;
  if(refreshBtn){
    refreshBtn.classList.toggle('spinning',busy);
    refreshBtn.disabled=busy;
    refreshBtn.setAttribute('aria-busy',busy?'true':'false');
  }
}

// Load one file body per request. Stores are guarded by the prefetch generation
// so a stale response from a superseded bundle is dropped.
function ensureFileLoaded(f){
  if(!liveFileUrl)return Promise.resolve();
  var key=fileKey(f);
  var path=String(f.path||'');
  var cl=String(f.cl||'default');
  if(recordHasBody(f)||loadedFiles[key]){
    if(perfEnabled){clientPerfEvent('cache-hit',{path:path,cl:cl});}
    return Promise.resolve();
  }
  if(inflightFiles[key])return inflightFiles[key];
  setLoadingIndicator(true);
  if(perfEnabled){
    clientPerfEvent('cache-miss',{path:path,cl:cl});
    clientPerfEvent('file-fetch',{path:path,cl:cl});
    clientPerfEvent('file-fetch-start',{path:path,cl:cl});
  }
  var gen=prefetchGen;
  var url=(liveFileUrl||'/file')+'&path='+encodeURIComponent(String(f.path||''))+'&cl='+encodeURIComponent(String(f.cl||'default'));
  var p=fetch(url,{cache:'no-store'})
    .then(function(res){if(!res.ok)throw new Error('load failed');return res.json();})
    .then(function(payload){
      var recs=payload&&Array.isArray(payload.data)?payload.data:[];
      var record=null;
      for(var i=0;i<recs.length;i++){
        if(recs[i]&&recs[i].kind==='file'){
          record=recs[i];
          break;
        }
      }
      if(gen===prefetchGen&&record)loadedFiles[key]=record;
      if(perfEnabled){clientPerfEvent('file-fetch-end',{path:path,cl:cl,status:'ok'});} 
    })
    .catch(function(){
      if(perfEnabled){clientPerfEvent('file-fetch-end',{path:path,cl:cl,status:'error'});} 
      throw new Error('load failed');
    });
  p['catch'](function(){}).then(function(){if(inflightFiles[key]===p)delete inflightFiles[key];setLoadingIndicator(false);});
  inflightFiles[key]=p;
  return p;
}

// Warm the cache for every file in the background so a click on any file is
// instant. Low concurrency, generation guarded so a refresh that changes the
// bundle abandons the old prefetch.
function prefetchFiles(){
  if(!liveFileUrl)return;
  var queue=[];
  for(var i=0;i<files.length;i++){
    if(recordHasBody(files[i])||loadedFiles[fileKey(files[i])])continue;
    queue.push(files[i]);
  }
  var gen=prefetchGen,idx=0,conc=2;
  function next(){
    if(gen!==prefetchGen||idx>=queue.length)return;
    ensureFileLoaded(queue[idx++])['catch'](function(){}).then(function(){if(gen===prefetchGen)next();});
  }
  for(var c=0;c<conc;c++)next();
}

function loadFileBody(f){
  var key=fileKey(f);
  var content=document.getElementById('pane-content');
  // Only flash a loading state when switching files; a same-file refresh keeps
  // the current body until the fresh one arrives.
  if(displayedFileKey!==key)content.innerHTML='<div id="empty">Loading '+esc(String(f.path||''))+'\u2026</div>';
  ensureFileLoaded(f)
    .then(function(){
      var rec=loadedFiles[key]||f;
      // Render only if this file is still the active selection, and only when the
      // body actually changed: re-rendering identical content would reset the
      // user's scroll on every window focus.
      if(activeFile&&!activeMergePath&&fileKey(activeFile)===key){
        activeFile=rec;
        if(displayedFileKey!==key||displayedFileSig!==recordBodySig(rec)){
          renderFileBody(rec);
        }
      }
    })
    .then(null,function(){
      if(activeFile&&!activeMergePath&&fileKey(activeFile)===key){
        displayedFileKey='';
        document.getElementById('pane-content').innerHTML='<div id="empty">Could not load '+esc(String(f.path||''))+'</div>';
      }
    });
}

function buildBlameCacheKey(f,sig,side){
  return fileKey(f)+'\\0'+String(sig||'')+'\\0'+(viewMode==='split'?'split':'unified')+'\\0'+String(side||'target');
}

function getCachedBlameData(f){
  var sig=recordBodySig(f);
  var target=blameCache[buildBlameCacheKey(f,sig,'target')]||null;
  var old=blameCache[buildBlameCacheKey(f,sig,'old')]||null;
  return target||old?{target:target,old:old}:null;
}

function guardBlameResponse(token,f,sig,scopeEl,cacheKey){
  if(activeMergePath||viewMode==='split')return false;
  if(cacheKey){
    return !!(scopeEl && scopeEl.isConnected && reviewStreamBlameRequestIds[cacheKey]===token && recordBodySig(f)===sig);
  }
  if(token!==blameRequestToken)return false;
  if(scopeEl){return !!(scopeEl.isConnected && recordBodySig(f)===sig);}
  return !!(activeFile && fileKey(activeFile)===fileKey(f) && recordBodySig(f)===sig);
}

function makeBlameEntry(state,label,title){
  return {state:state||'unsupported',label:label||'unsupported',title:title||'Blame unavailable'};
}

function normalizeBlameState(payload){
  if(!payload||typeof payload!=='object')return 'unsupported';
  if(payload.supported===false||payload.unsupported===true||payload.kind==='unsupported'||payload.type==='unsupported')return 'unsupported';
  if(payload.synthetic===true||payload.synthetic==='true'||payload.kind==='synthetic')return 'synthetic';
  if(payload.uncommitted===true||payload.uncommitted==='true'||payload.commitId==='uncommitted'||payload.commit==='uncommitted')return 'uncommitted';
  if(payload.missingCl===true||payload.clMissing===true||payload.cl===null||payload.cl==='')return 'missing-cl';
  var rows=Array.isArray(payload.data)?payload.data:[];
  if(rows.length){
    var first=rows[0];
    if(first&&typeof first==='object'){
      if(first.supported===false||first.unsupported===true||first.kind==='unsupported'||first.type==='unsupported')return 'unsupported';
      if(first.synthetic===true||first.synthetic==='true'||first.kind==='synthetic')return 'synthetic';
      if(first.uncommitted===true||first.uncommitted==='true'||first.commitId==='uncommitted'||first.commit==='uncommitted')return 'uncommitted';
      if(first.missingCl===true||first.clMissing===true||first.cl===null||first.cl==='')return 'missing-cl';
    }
  }
  return 'committed';
}

function formatBlameDate(rawDate){
  var value=String(rawDate||'').trim();
  if(!value)return '';
  var numeric=Number(value);
  var parsed=!isNaN(numeric)&&numeric>0?new Date(numeric<1000000000000?numeric*1000:numeric):new Date(value);
  return isNaN(parsed.getTime())?value:parsed.toLocaleString();
}

function normalizeBlameRecord(record,fallbackState){
  if(!record||typeof record!=='object')return makeBlameEntry(fallbackState,'unsupported','Blame unavailable');
  if(record.supported===false||record.unsupported===true||record.kind==='unsupported'||record.type==='unsupported')return makeBlameEntry('unsupported','unsupported','Blame unsupported');
  if(record.synthetic===true||record.synthetic==='true'||record.kind==='synthetic')return makeBlameEntry('uncommitted','uncommitted','Uncommitted target-side change');
  if(record.uncommitted===true||record.uncommitted==='true'||record.commitId==='uncommitted'||record.commit==='uncommitted')return makeBlameEntry('uncommitted','uncommitted','Uncommitted change');
  if(record.missingCl===true||record.clMissing===true||record.cl===null||record.cl==='')return makeBlameEntry('missing-cl','missing CL','Missing changelist');
  var commit=String(record.commitId||record.commit||record.sha||record.hash||'');
  if(commit){
    var shortCommit=commit.length>8?commit.slice(0,8):commit;
    var author=String(record.author||'').trim();
    var summary=String(record.summary||'').trim();
    var date=formatBlameDate(record.date);
    var label=author||summary||shortCommit;
    var title='Committed '+commit;
    if(author){
      title=author;
      if(summary)title+=' \u2014 '+summary;
      if(date)title+=' \u2014 '+date;
      title+=' ('+commit+')';
    }else if(summary){
      label=summary;
      title=summary;
      if(date)title+=' \u2014 '+date;
      title+=' ('+commit+')';
    }else if(date){
      title='Committed '+commit+' \u2014 '+date;
    }
    return makeBlameEntry('committed',label,title);
  }
  return makeBlameEntry(fallbackState,'unsupported','Blame unavailable');
}

function normalizeBlamePayload(payload){
  var state=normalizeBlameState(payload);
  var records=Array.isArray(payload&&payload.data)?payload.data:[];
  var entries=[];
  for(var i=0;i<records.length;i++){
    var record=records[i];
    if(!record||typeof record!=='object')continue;
    var line=Number(record.lineNumber||record.line||record.newLine||record.targetLine||record.targetLineNumber || record.oldLine);
    if(!isNaN(line)&&line>0){entries.push({line:String(line),entry:normalizeBlameRecord(record,state)});}
  }
  return {state:state,entries:entries};
}

function getBlameEntryForRow(blameData,row){
  var sideData=row&&row.kind==='del'?blameData&&blameData.old:blameData&&blameData.target;
  var fallback=makeBlameEntry(sideData&&sideData.state?sideData.state:'unsupported');
  if(!sideData||!sideData.entries||!sideData.entries.length)return fallback;
  var line=String(row&&row.kind==='del'?(row.oldLine!=null?row.oldLine:''):(row&&row.newLine!=null&&row.newLine!=='')?row.newLine:(row&&row.line!=null?row.line:''));
  if(!line){return fallback;}
  for(var i=0;i<sideData.entries.length;i++){
    if(sideData.entries[i]&&String(sideData.entries[i].line)===line){return sideData.entries[i].entry||fallback;}
  }
  return fallback;
}

function mapBlameRowsToDiffRows(rows,blameData){
  var mapped=[];
  if(!rows||!rows.length){return mapped;}
  for(var i=0;i<rows.length;i++){
    mapped.push(getBlameEntryForRow(blameData,rows[i]));
  }
  return mapped;
}

function needsOldSideBlame(f){
  var rows=parseDiffRows(getRecordDiff(f));
  for(var i=0;i<rows.length;i++){
    if(rows[i]&&rows[i].kind==='del')return true;
  }
  return false;
}

function buildBlameBlockSpans(blameEntries){
  var spans=[];
  if(!blameEntries||!blameEntries.length){return spans;}
  var blockStart=0;
  var blockSize=1;
  var prevMeta='';
  function meta(entry){return String(entry&&entry.state||'')+'|'+String(entry&&entry.label||'')+'|'+String(entry&&entry.title||'');}
  prevMeta=meta(blameEntries[0]);
  for(var i=1;i<blameEntries.length;i++){
    var curMeta=meta(blameEntries[i]);
    if(curMeta===prevMeta){
      blockSize++;
    }else{
      for(var j=blockStart;j<blockStart+blockSize;j++)spans.push(j===blockStart?blockSize:0);
      blockStart=i;
      blockSize=1;
      prevMeta=curMeta;
    }
  }
  for(var k=blockStart;k<blockStart+blockSize;k++)spans.push(k===blockStart?blockSize:0);
  return spans;
}

function ensureBlameSideForFile(f,side,token){
  var sig=recordBodySig(f);
  var cacheKey=buildBlameCacheKey(f,sig,side);
  if(blameCache[cacheKey])return Promise.resolve(blameCache[cacheKey]);
  blameCache[cacheKey]={state:'loading',entries:[]};
  return fetch(liveBlameUrl+'&path='+encodeURIComponent(String(f.path||''))+'&cl='+encodeURIComponent(String(f.cl||'default'))+'&side='+encodeURIComponent(side),{cache:'no-store'})
    .then(function(res){if(!res.ok)throw new Error('blame failed');return res.json();})
    .then(function(payload){
      if(guardBlameResponse(token,f,sig)){
        blameCache[cacheKey]=normalizeBlamePayload(payload);
        if(activeFile&&fileKey(activeFile)===fileKey(f))renderFileBody(resolveFileRecord(f)||f);
      }
    })
    .catch(function(){
      if(guardBlameResponse(token,f,sig)){
        blameCache[cacheKey]={state:'failed',entries:[]};
        if(activeFile&&fileKey(activeFile)===fileKey(f))renderFileBody(resolveFileRecord(f)||f);
      }
    });
}

function ensureBlameForFile(f){
  if(!liveBlameUrl||!blameEnabled||!f||activeMergePath||viewMode==='split')return Promise.resolve();
  var sig=recordBodySig(f);
  var targetKey=buildBlameCacheKey(f,sig,'target');
  var oldKey=buildBlameCacheKey(f,sig,'old');
  var needsOld=needsOldSideBlame(f);
  if(blameCache[targetKey]&&(!needsOld||blameCache[oldKey]))return Promise.resolve();
  var token=++blameRequestToken;
  return ensureBlameSideForFile(f,'target',token).then(function(){return needsOld?ensureBlameSideForFile(f,'old',token):Promise.resolve();});
}

function renderFileBody(f){
  displayedFileKey=fileKey(f);
  displayedFileSig=recordBodySig(f);
  var content=document.getElementById('pane-content');
  content.innerHTML='';
  var lang=detectLang(String(f.path||''));
  var blameData=blameEnabled&&liveBlameUrl&&!activeMergePath&&viewMode!=='split'?getCachedBlameData(f):null;
  if(perfEnabled){clientPerfEvent('active-file-render',{path:String(f.path||''),cl:String(f.cl||'default'),viewMode:viewMode});}
  var finishPerfSpan=perfEnabled?clientPerfSpan('active-file-render',{path:String(f.path||''),cl:String(f.cl||'default'),viewMode:viewMode}):function(){};
  if(viewMode==='split'){
    if(blameEnabled&&liveBlameUrl&&!activeMergePath){
      var unsupported=document.createElement('div');
      unsupported.className='blame-unsupported';
      unsupported.textContent='Blame gutter is unavailable in split view';
      content.appendChild(unsupported);
    }
    content.appendChild(renderSplit(f,lang));
  }else{
    content.appendChild(renderUnified(f,lang,blameData));
  }
  applyCtxVisibility();
  finishPerfSpan({path:String(f.path||''),cl:String(f.cl||'default'),viewMode:viewMode});
  if(blameEnabled&&liveBlameUrl&&!activeMergePath&&viewMode!=='split'){ensureBlameForFile(f);}
}

function findMergeLink(p){
  var nodes=clFilesEl.querySelectorAll('[data-merge-file]');
  for(var i=0;i<nodes.length;i++){
    if(nodes[i].getAttribute('data-merge-file')===String(p))return nodes[i];
  }
  return null;
}

function openMerge(p,el){
  var m=merges.find(function(x){return String(x.path)===String(p);});
  if(!m)return;
  activeMergePath=String(p);
  activeFile=null;
  if(activeEl)activeEl.classList.remove('active');
  activeEl=el||findMergeLink(p);
  if(activeEl)activeEl.classList.add('active');
  activeEditUnlocked=false;
  showMerge(m);
}

function showMerge(m){
  var content=document.getElementById('pane-content');
  content.innerHTML='';
  content.appendChild(renderMergeView(m));
}

function sideName(m,which){
  if(which==='current')return String(m.currentName||m.currentRef||'current');
  if(which==='other')return String(m.otherName||m.otherRef||'other');
  return 'base';
}

function renderMergeView(m){
  var wrap=document.createElement('div');
  wrap.className='merge-wrap';
  wrap.setAttribute('data-merge-view',String(m.path));
  var head=document.createElement('div');
  head.className='merge-head';
  head.innerHTML='Resolve <b>'+esc(m.path)+'</b> \u2014 pick a side for each chunk.';
  var legend=document.createElement('div');
  legend.className='merge-legend';
  legend.innerHTML=
    '<span class="bas">base (ancestor)</span>'+
    '<span class="cur">current: '+esc(sideName(m,'current'))+'</span>'+
    '<span class="oth">other: '+esc(sideName(m,'other'))+'</span>';
  head.appendChild(legend);
  wrap.appendChild(head);
  var chunks=mergeChunks
    .filter(function(c){return String(c.path)===String(m.path);})
    .sort(function(a,b){return Number(a.ordinal)-Number(b.ordinal);});
  chunks.forEach(function(c,idx){wrap.appendChild(renderMergeChunk(m,c,idx));});
  var whole=document.createElement('div');
  whole.className='merge-actions merge-whole';
  whole.appendChild(makeButton('Accept entire file: '+sideName(m,'current'),function(){wholeFileAccept(m,String(m.currentRef));}));
  whole.appendChild(makeButton('Accept entire file: '+sideName(m,'other'),function(){wholeFileAccept(m,String(m.otherRef));}));
  wrap.appendChild(whole);
  var result=document.createElement('div');
  result.className='merge-result';
  var rh=document.createElement('div');
  rh.className='merge-result-head';
  rh.textContent='Result (current worktree projection)';
  var rb=document.createElement('pre');
  rb.textContent=(m.result==null?'(file deleted by the current decisions)':String(m.result));
  result.appendChild(rh);result.appendChild(rb);
  wrap.appendChild(result);
  return wrap;
}

function renderMergeChunk(m,c,idx){
  var resolved=String(c.status)==='resolved';
  var accepted=resolved?String(c.accepted):'';
  var box=document.createElement('div');
  box.className='merge-chunk'+(resolved?' resolved':'');
  box.setAttribute('data-merge-chunk',String(c.chunk));
  var bar=document.createElement('div');
  bar.className='merge-chunk-bar';
  var label=document.createElement('span');
  label.textContent='Chunk '+(idx+1);
  var st=document.createElement('span');
  if(resolved){st.className='st-resolved';st.textContent='resolved \u2192 '+esc(accepted);}
  else{st.className='st-unresolved';st.textContent='unresolved';}
  bar.appendChild(label);bar.appendChild(st);
  box.appendChild(bar);
  var sides=document.createElement('div');
  sides.className='merge-sides';
  sides.appendChild(makeSidePane('bas','base',c.base,accepted==='base'));
  sides.appendChild(makeSidePane('cur',sideName(m,'current'),c.current,accepted!==''&&accepted===String(m.currentRef)));
  sides.appendChild(makeSidePane('oth',sideName(m,'other'),c.other,accepted!==''&&accepted===String(m.otherRef)));
  box.appendChild(sides);
  var actions=document.createElement('div');
  actions.className='merge-actions';
  actions.appendChild(makeChunkAcceptButton(m,c,String(m.currentRef),'Accept '+sideName(m,'current'),accepted===String(m.currentRef)));
  actions.appendChild(makeChunkAcceptButton(m,c,String(m.otherRef),'Accept '+sideName(m,'other'),accepted===String(m.otherRef)));
  actions.appendChild(makeChunkAcceptButton(m,c,'base','Accept base',accepted==='base'));
  box.appendChild(actions);
  return box;
}

function makeSidePane(cls,name,text,isAccepted){
  var d=document.createElement('div');
  d.className='merge-side'+(text==null?' absent':'')+(isAccepted?' accepted':'');
  var h=document.createElement('div');
  h.className='merge-side-head '+cls;
  h.textContent=name;h.title=name;
  d.appendChild(h);
  var pre=document.createElement('pre');
  pre.textContent=(text==null?'(absent \u2014 taking this side deletes the file)':String(text));
  d.appendChild(pre);
  return d;
}

function makeChunkAcceptButton(m,c,ref,label,isAccepted){
  var b=document.createElement('button');
  b.textContent=label;
  b.setAttribute('data-accept-ref',ref);
  b.setAttribute('data-accept-chunk',String(c.chunk));
  if(isAccepted)b.className='accepted';
  b.addEventListener('click',function(){chunkAccept(m,String(c.chunk),ref);});
  return b;
}

function makeButton(label,fn){
  var b=document.createElement('button');
  b.textContent=label;
  b.addEventListener('click',fn);
  return b;
}

function chunkAccept(m,chunkId,ref){
  if(liveActionUrl){
    executeAction({action:'resolveTakeChunk',path:String(m.path),chunk:chunkId,ref:ref});
  }else{
    copyGenerated('sd resolve '+q(String(m.path))+' -c '+q(chunkId)+' -a '+q(ref));
  }
}

function wholeFileAccept(m,ref){
  if(liveActionUrl){
    executeAction({action:'resolveTakeRef',path:String(m.path),ref:ref});
  }else{
    copyGenerated('sd resolve '+q(String(m.path))+' -a '+q(ref));
  }
}

function isRecordEditable(f){
  return !isRecordReadOnly(f);
}

function isRecordReadOnly(f){
  return !!(f&&f.readOnly===true);
}

function isRecordEditUnlocked(f){
  return isRecordEditable(f)&&!!editLocks[fileKey(f)];
}

function fileEditState(f){
  if(isRecordReadOnly(f))return 'read-only';
  return isRecordEditUnlocked(f)?'unlocked':'locked';
}

function getRecordDiff(f){
  var diff=typeof f.diff==='string'?f.diff:'';
  if(diff)return diff;
  var oldText=getCanonicalText(f,['oldContent','oldText','beforeContent','before','old']);
  var newText=getCanonicalText(f,['newContent','newText','afterContent','after','new']);
  if(oldText==null&&newText==null)return '';
  if(oldText==null)oldText='';
  if(newText==null)newText='';
  return buildCanonicalDiff(oldText,newText,hasFullContentRecord(f));
}

function hasFullContentRecord(f){
  return typeof f.oldContent==='string' || typeof f.newContent==='string' ||
    (f.orig&&typeof f.orig==='object'&&typeof f.orig.content==='string') ||
    (f.changed&&typeof f.changed==='object'&&typeof f.changed.content==='string');
}

function getCanonicalText(f,names){
  for(var i=0;i<names.length;i++){
    var value=f[names[i]];
    if(typeof value==='string'){return value;}
    if(value!=null&&value!==''){return String(value);}
  }
  if(names[0]&&String(names[0]).toLowerCase().indexOf('old')===0){
    var oldRef=f.orig;
    if(oldRef&&typeof oldRef==='object'&&typeof oldRef.content==='string')return oldRef.content;
  }else if(names[0]&&String(names[0]).toLowerCase().indexOf('new')===0){
    var newRef=f.changed;
    if(newRef&&typeof newRef==='object'&&typeof newRef.content==='string')return newRef.content;
  }
  return null;
}

function buildCanonicalDiff(oldText,newText,fullContext){
  var oldLines=splitContentLines(oldText);
  var newLines=splitContentLines(newText);
  if(fullContext){return buildFullContextDiff(oldLines,newLines);}
  var prefix=0;
  while(prefix<oldLines.length&&prefix<newLines.length&&oldLines[prefix]===newLines[prefix])prefix++;
  var oldLen=oldLines.length-prefix;
  var newLen=newLines.length-prefix;
  var suffix=0;
  while(suffix<oldLen&&suffix<newLen&&oldLines[oldLines.length-1-suffix]===newLines[newLines.length-1-suffix])suffix++;
  var oldMiddle=oldLines.slice(prefix,oldLines.length-suffix);
  var newMiddle=newLines.slice(prefix,newLines.length-suffix);
  if(!oldMiddle.length&&!newMiddle.length)return '';
  var header='@@ -'+(prefix+1)+','+Math.max(oldMiddle.length,1)+' +'+(prefix+1)+','+Math.max(newMiddle.length,1)+' @@';
  var out=[header];
  for(var i=0;i<oldMiddle.length;i++)out.push('-'+oldMiddle[i]);
  for(var j=0;j<newMiddle.length;j++)out.push('+'+newMiddle[j]);
  return out.join('\\n');
}

function buildFullContextDiff(oldLines,newLines){
  var out=['@@ -1,'+oldLines.length+' +1,'+newLines.length+' @@'];
  var head=0;
  while(head<oldLines.length&&head<newLines.length&&oldLines[head]===newLines[head])head++;
  var tail=0;
  while(tail<oldLines.length-head&&tail<newLines.length-head&&oldLines[oldLines.length-1-tail]===newLines[newLines.length-1-tail])tail++;
  for(var p=0;p<head;p++)out.push(' '+oldLines[p]);
  var oldMid=oldLines.slice(head,oldLines.length-tail);
  var newMid=newLines.slice(head,newLines.length-tail);
  // This runs only for a record that reached the page without a server diff.
  // The server ships an exact full-context diff at any size, so the honest
  // trade here is a coarse middle over a table that would freeze the tab.
  if(oldMid.length*newMid.length>4000000){
    for(var d=0;d<oldMid.length;d++)out.push('-'+oldMid[d]);
    for(var a=0;a<newMid.length;a++)out.push('+'+newMid[a]);
  }else{
    var memo=Array.from({length:oldMid.length+1},function(){return Array(newMid.length+1).fill(0);});
    for(var i=oldMid.length-1;i>=0;i--){
      for(var j=newMid.length-1;j>=0;j--){
        if(oldMid[i]===newMid[j])memo[i][j]=memo[i+1][j+1]+1;
        else memo[i][j]=Math.max(memo[i+1][j],memo[i][j+1]);
      }
    }
    var x=0,y=0;
    while(x<oldMid.length||y<newMid.length){
      if(x<oldMid.length&&y<newMid.length&&oldMid[x]===newMid[y]){
        out.push(' '+newMid[y]);
        x++;y++;
      }else if(y<newMid.length&&(x===oldMid.length||memo[x][y+1]>=memo[x+1][y])){
        out.push('+'+newMid[y]);
        y++;
      }else if(x<oldMid.length){
        out.push('-'+oldMid[x]);
        x++;
      }
    }
  }
  for(var s=oldLines.length-tail;s<oldLines.length;s++)out.push(' '+oldLines[s]);
  return out.join('\\n');
}

function splitContentLines(text){
  var lines=String(text==null?'':text).split(/\\r?\\n/);
  if(lines.length&&lines[lines.length-1]==='')lines.pop();
  return lines;
}

function splitLines(diff){
  var lines=String(diff||'').split(/\\r?\\n/);
  if(lines.length&&lines[lines.length-1]==='')lines.pop();
  return lines;
}

function parseDiffRows(diff){
  var lines=splitLines(diff),rows=[],oldLine=0,newLine=0;
  for(var i=0;i<lines.length;i++){
    var raw=lines[i];
    var h=raw.match(/^@@ -([0-9]+)(?:,[0-9]+)? [+]([0-9]+)(?:,[0-9]+)? @@/);
    if(h){oldLine=Number(h[1]);newLine=Number(h[2]);continue;}
    if(!raw)continue;
    var p=raw.charAt(0);
    if(p==='+'){
      rows.push({kind:'add',text:raw.slice(1),line:newLine,workLine:newLine,oldLine:'',newLine:newLine});
      newLine++;
    }else if(p==='-'){
      rows.push({kind:'del',text:raw.slice(1),line:oldLine,workLine:Math.max(newLine,1),oldLine:oldLine,newLine:''});
      oldLine++;
    }else if(p===' '){
      rows.push({kind:'ctx',text:raw.slice(1),line:newLine,workLine:newLine,oldLine:oldLine,newLine:newLine});
      oldLine++;newLine++;
    }
  }
  return rows;
}

var CONTEXT_RADIUS=10;

function appendRows(tbl,rows,f,lang,blameData){
  var showBlame=!!blameData;
  var blameEntries=showBlame?mapBlameRowsToDiffRows(rows,blameData):[];
  var spans=showBlame?buildBlameBlockSpans(blameEntries):[];
  var runs=buildContextRuns(rows);
  for(var runIndex=0,group=0,rowIndex=0;runIndex<runs.length;runIndex++){
    var run=runs[runIndex];
    if(run.kind==='hidden'){
      var id='g'+(++group);
      // Blame adds a leading column; span the full row so the label can center.
      tbl.appendChild(buildElideRow(id,run.rows,showBlame?4:3));
      for(var hr=0;hr<run.rows.length;hr++){
        tbl.appendChild(buildRow(run.rows[hr],f,lang,id,showBlame,blameEntries[rowIndex],spans[rowIndex]||0,spans[rowIndex]>0));
        rowIndex++;
      }
      continue;
    }
    for(var ri=0;ri<run.rows.length;ri++){
      tbl.appendChild(buildRow(run.rows[ri],f,lang,'',showBlame,blameEntries[rowIndex],spans[rowIndex]||0,spans[rowIndex]>0));
      rowIndex++;
    }
  }
}

function buildContextRuns(rows){
  var out=[];
  for(var i=0;i<rows.length;i++){
    if(rows[i].kind!=='ctx'){
      out.push({kind:'visible',rows:[rows[i]]});
      continue;
    }
    var ctxRows=[];
    while(i<rows.length&&rows[i].kind==='ctx'){ctxRows.push(rows[i]);i++;}
    i--;
    var hasBefore=out.length>0;
    var hasAfter=i<rows.length-1;
    if(!hasBefore&&!hasAfter){
      out.push({kind:'visible',rows:ctxRows});
      continue;
    }
    var before=hasBefore?Math.min(CONTEXT_RADIUS,ctxRows.length):0;
    var after=hasAfter?Math.min(CONTEXT_RADIUS,ctxRows.length-before):0;
    var head=ctxRows.slice(0,before);
    var hidden=ctxRows.slice(before,ctxRows.length-after);
    var tail=after>0?ctxRows.slice(ctxRows.length-after):[];
    if(head.length)out.push({kind:'visible',rows:head});
    if(hidden.length)out.push({kind:'hidden',rows:hidden});
    if(tail.length)out.push({kind:'visible',rows:tail});
  }
  return out;
}

function buildElideRow(group,rows,colSpan){
  var tr=document.createElement('tr');
  tr.className='elide-row';
  tr.setAttribute('data-elision-marker',group);
  // One full-width cell. A line-range in the fixed 46px .ln column overflowed into the label.
  var td=document.createElement('td');
  td.className='tx';
  td.colSpan=colSpan||3;
  td.textContent=formatUnmodifiedGapLabel(rows.length);
  tr.appendChild(td);
  tr.addEventListener('click',function(){
    expandedContextGroups[group]=true;
    applyCtxVisibility();
  });
  return tr;
}

function buildRow(row,f,lang,group,showBlame,blameEntry,blockSpan,isLead){
  var t=row.kind;
  var chg=t!=='ctx';
  var tr=document.createElement('tr');
  tr.className=t;
  if(t==='ctx'&&group){tr.setAttribute('data-elided-context',group);}
  if(chg){
    var workLine=String(row.workLine||row.line||1);
    tr.setAttribute('data-context-menu',t);
    tr.setAttribute('data-file',String(f.path));
    tr.setAttribute('data-cl',String(f.cl||'default'));
    tr.setAttribute('data-work-line',workLine);
    // Keep data-line for navigate targets and note anchors.
    tr.setAttribute('data-line',workLine);
  }
  // Hunk-style: change identity is row tint + left accent, not +/- glyphs.
  var ln=document.createElement('td');ln.className='ln';ln.textContent=String(row.line||'');
  var mk=document.createElement('td');mk.className='mk';mk.setAttribute('aria-hidden','true');
  var tx=document.createElement('td');tx.className='tx';
  if(chg&&isRecordEditUnlocked(f)){tx.setAttribute('contenteditable','true');tx.setAttribute('spellcheck','false');}
  appendHighlighted(tx,row.text,lang);
  if(showBlame){
    var blameEl=document.createElement('td');
    blameEl.className='blame';
    if(!isLead){
      blameEl.style.display='none';
    }else if(blameEntry){
      blameEl.className='blame blame-state-'+(blameEntry.state||'unsupported');
      blameEl.textContent=blameEntry.label||'unsupported';
      blameEl.title=blameEntry.title||'';
      blameEl.setAttribute('role','button');
      blameEl.tabIndex=0;
      blameEl.addEventListener('click',function(){copyGenerated(blameEl.title);});
      blameEl.addEventListener('keydown',function(e){
        if(e.key==='Enter'||e.key===' '){
          e.preventDefault();
          copyGenerated(blameEl.title);
        }
      });
      if(blockSpan>1)blameEl.setAttribute('rowspan',String(blockSpan));
    }
    tr.appendChild(blameEl);
  }
  tr.appendChild(ln);tr.appendChild(mk);tr.appendChild(tx);
  return tr;
}

function renderUnified(f,lang,blameData){
  var tbl=document.createElement('table');
  tbl.className='dtbl';
  tbl.setAttribute('data-language',lang);
  var rows=parseDiffRows(getRecordDiff(f));
  appendRows(tbl,rows,f,lang,blameData);
  return tbl;
}

function renderSplit(f,lang){
  var wrap=document.createElement('div');
  wrap.className='split-grid';
  wrap.setAttribute('data-language',lang);
  var rows=parseDiffRows(getRecordDiff(f));
  // Pair rows so left and right stay aligned in a single table: context lines sit
  // on both sides; a change block pairs each removed line with an added line and
  // pads the shorter side with a blank cell.
  var pairs=[];
  var i=0;
  while(i<rows.length){
    if(rows[i].kind==='ctx'){
      pairs.push({kind:'ctx',left:rows[i],right:rows[i]});
      i++;
    }else{
      var dels=[],adds=[];
      while(i<rows.length&&rows[i].kind!=='ctx'){
        if(rows[i].kind==='del')dels.push(rows[i]);
        else adds.push(rows[i]);
        i++;
      }
      var n=Math.max(dels.length,adds.length);
      for(var k=0;k<n;k++){pairs.push({kind:'chg',left:dels[k]||null,right:adds[k]||null});}
    }
  }
  var tbl=document.createElement('table');
  tbl.className='dtbl split';
  var cg=document.createElement('colgroup');
  ['c-ln','c-mk','c-tx','c-gut','c-ln','c-mk','c-tx'].forEach(function(c){
    var col=document.createElement('col');col.className=c;cg.appendChild(col);
  });
  tbl.appendChild(cg);
  appendSplitRows(tbl,pairs,f,lang);
  wrap.appendChild(tbl);
  return wrap;
}

function buildChangeOverviewRuns(changedRows,main){
  var runs=[];
  var currentRun=null;
  var height=Math.max(1,main.scrollHeight);
  var mainRect=main.getBoundingClientRect();
  for(var c=0;c<changedRows.length;c++){
    var row=changedRows[c];
    var kind='chg';
    if(row.classList.contains('add'))kind='add';
    else if(row.classList.contains('del'))kind='del';
    else if(row.classList.contains('chg')){
      var half=row.querySelector('.del,.add');
      if(half){kind=half.classList.contains('del')?'del':'add';}
    }
    var rowRect=row.getBoundingClientRect();
    var rowTop=(rowRect.top-mainRect.top)+main.scrollTop;
    var rowBottom=(rowRect.bottom-mainRect.top)+main.scrollTop;
    if(!currentRun||currentRun.kind!==kind){
      if(currentRun)runs.push(currentRun);
      currentRun={kind:kind,top:rowTop,bottom:rowBottom};
    }else{
      if(rowBottom>currentRun.bottom)currentRun.bottom=rowBottom;
    }
  }
  if(currentRun)runs.push(currentRun);
  for(var i=0;i<runs.length;i++){
    var run=runs[i];
    var topPercent=Math.max(0,Math.min(98,Math.round((run.top/height)*100)));
    var bottomPercent=Math.max(0,Math.min(100,Math.round((run.bottom/height)*100)));
    run.topPercent=topPercent;
    run.heightPercent=Math.max(1,bottomPercent-topPercent);
  }
  return runs;
}

function updateChangeOverview(){
  var rail=document.querySelector('[data-change-overview="scrollbar"]');
  var main=document.querySelector('.review-stream-main');
  if(!rail||!main)return;
  rail.innerHTML='';
  var changedRows=Array.prototype.slice.call(main.querySelectorAll('[data-context-menu]'));
  var runs=buildChangeOverviewRuns(changedRows,main);
  for(var c=0;c<runs.length;c++){
    var marker=document.createElement('span');
    var run=runs[c];
    marker.className='change-overview-marker '+run.kind;
    marker.setAttribute('data-change-overview-marker',run.kind);
    marker.style.top=run.topPercent+'%';
    marker.style.height=run.heightPercent+'%';
    rail.appendChild(marker);
  }
  paintThreadOverviewMarks(rail,main);
}

function paintThreadOverviewMarks(rail,main){
  if(!rail||!main)return;
  var rows=listThreadRows();
  var height=Math.max(1,main.scrollHeight);
  var mainRect=main.getBoundingClientRect();
  for(var i=0;i<rows.length;i++){
    var row=rows[i];
    var rowRect=row.getBoundingClientRect();
    var rowTop=(rowRect.top-mainRect.top)+main.scrollTop;
    var topPercent=Math.max(0,Math.min(98,Math.round((rowTop/height)*100)));
    var marker=document.createElement('span');
    marker.className='change-overview-marker thread';
    marker.setAttribute('data-change-overview-marker','thread');
    marker.style.top=topPercent+'%';
    marker.style.height='4px';
    rail.appendChild(marker);
  }
}

function appendSplitRows(tbl,pairs,f,lang){
  var runs=buildContextRuns(pairs);
  for(var runIndex=0,group=0;runIndex<runs.length;runIndex++){
    var run=runs[runIndex];
    if(run.kind==='hidden'){
      var id='s'+(++group);
      tbl.appendChild(buildSplitElideRow(id,run.rows));
      for(var hr=0;hr<run.rows.length;hr++){
        tbl.appendChild(buildSplitRow(run.rows[hr],f,lang,id));
      }
      continue;
    }
    for(var ri=0;ri<run.rows.length;ri++){
      tbl.appendChild(buildSplitRow(run.rows[ri],f,lang,''));
    }
  }
}

function buildSplitElideRow(group,ctxPairs){
  var tr=document.createElement('tr');
  tr.className='elide-row';
  tr.setAttribute('data-elision-marker',group);
  var td=document.createElement('td');
  td.className='tx';
  td.colSpan=7;
  td.textContent=formatUnmodifiedGapLabel(ctxPairs.length);
  tr.appendChild(td);
  tr.addEventListener('click',function(){expandedContextGroups[group]=true;applyCtxVisibility();});
  return tr;
}

function buildSplitRow(pair,f,lang,group){
  var tr=document.createElement('tr');
  tr.className=pair.kind==='chg'?'chg':'ctx';
  if(pair.kind==='ctx'&&group){tr.setAttribute('data-elided-context',group);}
  var changeRow=pair.right||pair.left;
  if(pair.kind==='chg'&&changeRow){
    var workLine=String(changeRow.workLine||changeRow.line||1);
    tr.setAttribute('data-context-menu','chg');
    tr.setAttribute('data-file',String(f.path));
    tr.setAttribute('data-cl',String(f.cl||'default'));
    tr.setAttribute('data-work-line',workLine);
    tr.setAttribute('data-line',workLine);
  }
  appendSplitHalf(tr,pair.left,pair.kind==='chg'?'del':'ctx',f,lang);
  var gut=document.createElement('td');gut.className='gut';tr.appendChild(gut);
  appendSplitHalf(tr,pair.right,pair.kind==='chg'?'add':'ctx',f,lang);
  return tr;
}

function appendSplitHalf(tr,row,kind,f,lang){
  var ln=document.createElement('td');ln.className='ln';
  var mk=document.createElement('td');mk.className='mk';
  var tx=document.createElement('td');tx.className='tx';
  if(!row){
    ln.classList.add('half-empty');mk.classList.add('half-empty');tx.classList.add('half-empty');
    tr.appendChild(ln);tr.appendChild(mk);tr.appendChild(tx);
    return;
  }
  if(kind==='del'){mk.classList.add('del');tx.classList.add('del');ln.classList.add('del');}
  else if(kind==='add'){mk.classList.add('add');tx.classList.add('add');ln.classList.add('add');}
  ln.textContent=String(row.line||'');
  mk.setAttribute('aria-hidden','true');
  if(kind!=='ctx'&&isRecordEditUnlocked(f)){tx.setAttribute('contenteditable','true');tx.setAttribute('spellcheck','false');}
  appendHighlighted(tx,row.text,lang);
  tr.appendChild(ln);tr.appendChild(mk);tr.appendChild(tx);
}

var LANG_MAP={'.ts':'typescript','.tsx':'typescript','.js':'javascript','.jsx':'javascript','.py':'python','.go':'go','.rs':'rust','.rb':'ruby','.css':'css','.html':'html'};
function detectLang(p){
  var dot=p.lastIndexOf('.');
  if(dot<0)return '';
  return LANG_MAP[p.slice(dot).toLowerCase()]||'';
}

var KW_RE=/\\b(const|let|var|function|return|export|import|default|class|interface|type|if|else|for|while|do|switch|case|break|continue|new|this|super|null|undefined|true|false|void|async|await|extends|implements|from|of|in|instanceof|typeof|delete|throw|try|catch|finally)\\b/g;
function appendHighlighted(parent,text,lang){
  if(!lang){parent.textContent=text;return;}
  KW_RE.lastIndex=0;
  var last=0,match;
  while((match=KW_RE.exec(text))!==null){
    if(match.index>last)parent.appendChild(document.createTextNode(text.slice(last,match.index)));
    var span=document.createElement('span');
    span.className='tok-keyword';
    span.setAttribute('data-syntax-token','keyword');
    span.textContent=match[0];
    parent.appendChild(span);
    last=match.index+match[0].length;
  }
  if(last<text.length)parent.appendChild(document.createTextNode(text.slice(last)));
}

function applyCtxVisibility(){
  var rows=document.querySelectorAll('[data-elided-context]');
  for(var i=0;i<rows.length;i++){
    var group=rows[i].getAttribute('data-elided-context');
    var rowSection=rows[i].closest?rows[i].closest('.review-stream-file-section'):null;
    var rowKey=rowSection?rowSection.getAttribute('data-review-stream-file-key'):'';
    var rowCtxVisible=rowKey&&fileCtxVisible[rowKey]!==undefined?!!fileCtxVisible[rowKey]:ctxVisible;
    if(rowCtxVisible||expandedContextGroups[group])rows[i].classList.add('show');
    else rows[i].classList.remove('show');
  }
  var markers=document.querySelectorAll('[data-elision-marker]');
  for(var j=0;j<markers.length;j++){
    var markerGroup=markers[j].getAttribute('data-elision-marker');
    var markerSection=markers[j].closest?markers[j].closest('.review-stream-file-section'):null;
    var markerKey=markerSection?markerSection.getAttribute('data-review-stream-file-key'):'';
    var markerCtxVisible=markerKey&&fileCtxVisible[markerKey]!==undefined?!!fileCtxVisible[markerKey]:ctxVisible;
    if(markerCtxVisible||expandedContextGroups[markerGroup])markers[j].classList.add('hidden');
    else markers[j].classList.remove('hidden');
  }
  var ctxBtns=document.querySelectorAll('.ctx-btn');
  for(var c=0;c<ctxBtns.length;c++){
    var isAll=ctxBtns[c].getAttribute('data-ctx-mode')==='all';
    if(isAll===ctxVisible)ctxBtns[c].classList.add('active');
    else ctxBtns[c].classList.remove('active');
  }
  var fileCtxBtns=document.querySelectorAll('.file-ctx-btn');
  for(var fcb=0;fcb<fileCtxBtns.length;fcb++){
    var key=fileCtxBtns[fcb].getAttribute('data-review-stream-file-key')||'';
    var mode=fileCtxBtns[fcb].getAttribute('data-file-ctx-mode')||'changes';
    var visible=key&&fileCtxVisible[key]!==undefined?!!fileCtxVisible[key]:ctxVisible;
    if((mode==='all')===visible)fileCtxBtns[fcb].classList.add('active');
    else fileCtxBtns[fcb].classList.remove('active');
  }
  requestAnimationFrame(updateChangeOverview);
}

var ctxModeBtns=document.querySelectorAll('.ctx-btn');
for(var cm=0;cm<ctxModeBtns.length;cm++){
  (function(btn){
    btn.addEventListener('click',function(){
      ctxVisible=btn.getAttribute('data-ctx-mode')==='all';
      fileCtxVisible={};
      applyCtxVisibility();
    });
  })(ctxModeBtns[cm]);
}

updateBlameToggle();

if(blameToggleEl){
  blameToggleEl.addEventListener('click',function(){
    if(!liveBlameUrl)return;
    blameEnabled=!blameEnabled;
    updateBlameToggle();
    if(activeFile&&!activeMergePath){renderReviewStream();}
  });
}

bindReviewStreamNavigation();

document.getElementById('refresh-data').addEventListener('click',function(){
  refreshData(false);
});

if(liveToggleEl){
  liveToggleEl.addEventListener('click',function(){
    setLiveEnabled(!liveEnabled);
  });
}

window.addEventListener('focus',function(){
  if(liveEnabled)pollLiveRevision();
});

document.addEventListener('visibilitychange',function(){
  if(!document.hidden&&liveEnabled)pollLiveRevision();
});

function liveProbeUrl(){
  if(!liveDataUrl)return '';
  try{
    var u=new URL(liveDataUrl,location.href);
    u.pathname='/live';
    return u.pathname+u.search;
  }catch(e){
    return '/live'+location.search;
  }
}

function formatLiveStatus(){
  if(!liveEnabled&&livePhase==='idle')return '';
  if(livePhase==='refreshing')return 'Updating';
  if(livePhase==='stale')return liveError?('Stale: '+liveError):'Stale';
  if(livePhase==='error')return liveError?('Error: '+liveError):'Error';
  if(liveEnabled)return '';
  return '';
}

function paintLiveChrome(){
  if(liveToggleEl){
    liveToggleEl.classList.toggle('active',!!liveEnabled);
    liveToggleEl.setAttribute('aria-pressed',liveEnabled?'true':'false');
    liveToggleEl.setAttribute('data-live-phase',livePhase);
  }
  if(liveStatusEl){
    liveStatusEl.textContent=formatLiveStatus();
    liveStatusEl.setAttribute('data-live-phase',liveEnabled?livePhase:'idle');
  }
}

function setLiveEnabled(next){
  liveEnabled=!!next;
  liveError='';
  livePhase=liveEnabled?'live':'idle';
  paintLiveChrome();
  if(livePollTimer){clearInterval(livePollTimer);livePollTimer=null;}
  if(liveEnabled&&liveDataUrl){
    livePollTimer=setInterval(function(){pollLiveRevision();},LIVE_POLL_MS);
    pollLiveRevision();
  }
}

function pollLiveRevision(){
  if(!liveEnabled||!liveDataUrl)return;
  if(refreshInFlight)return;
  var probe=liveProbeUrl();
  if(!probe)return;
  fetch(probe,{cache:'no-store'})
    .then(function(res){
      if(!res.ok)throw new Error('live probe failed');
      return res.json();
    })
    .then(function(payload){
      handlePendingNavigate(payload&&payload.pendingNavigate);
      var nextThreadRev=typeof payload.threadRev==='number'?payload.threadRev:reviewThreadRev;
      if(nextThreadRev!==reviewThreadRev){
        reviewThreadRev=nextThreadRev;
        refreshReviewThreads(true);
      }
      var nextRevision=typeof payload.liveRevision==='number'?payload.liveRevision:liveServerRevision;
      if(nextRevision!==liveServerRevision){
        refreshData(true);
      }else if(livePhase==='error'||livePhase==='stale'){
        livePhase='live';
        liveError='';
        paintLiveChrome();
      }
    })
    .catch(function(){
      // Probe failures are soft; the next tick retries without turning Live off.
    });
}

// Agent navigate is independent of the Live toggle so CLI can point the UI
// without requiring the human to enable FS refresh.
var lastAppliedNavId='';
var navPollTimer=null;
function handlePendingNavigate(cmd){
  if(!cmd||!cmd.id||!cmd.target||!cmd.target.file)return;
  if(String(cmd.id)===lastAppliedNavId)return;
  lastAppliedNavId=String(cmd.id);
  var path=String(cmd.target.file);
  var f=null;
  for(var i=0;i<files.length;i++){
    if(String(files[i].path||'')===path){f=files[i];break;}
  }
  var ok=false;
  if(f){
    if(document.querySelector('[data-review-stream-navigation]')){
      jumpToReviewStreamFile(f,findFileLink(f));
    }else{
      showFile(f,findFileLink(f));
    }
    ok=true;
    if(cmd.target.hunkId){
      var hunkId=String(cmd.target.hunkId).replace(/"/g,'');
      var hunk=document.querySelector('[data-hunk-id="'+hunkId+'"]');
      if(hunk){
        try{hunk.scrollIntoView({block:'center'});}catch(e){}
        activeHunkEl=hunk;
      }
    }else if(cmd.target.line){
      var line=String(cmd.target.line);
      var lineEl=document.querySelector('[data-line="'+line+'"],[data-new-line="'+line+'"],[data-ln-new="'+line+'"]');
      if(lineEl){
        try{lineEl.scrollIntoView({block:'center'});}catch(e){}
      }
    }
    toast('Navigated to '+path);
  }else{
    toast('Navigate missed: '+path);
  }
  ackAgentNavigate(String(cmd.id),ok?'applied':'failed',ok?undefined:('file not in current bundle: '+path));
}
function ackAgentNavigate(id,status,error){
  if(!liveDataUrl)return;
  var url='';
  try{
    var u=new URL(liveDataUrl,location.href);
    u.pathname='/navigate';
    url=u.pathname+u.search;
  }catch(e){
    url='/navigate'+location.search;
  }
  var payload={ack:true,id:id,status:status};
  if(error)payload.error=error;
  fetch(url,{
    method:'POST',
    headers:{'Content-Type':'application/json'},
    body:JSON.stringify(payload),
    cache:'no-store'
  }).catch(function(){});
}
function pollAgentNavigate(){
  if(!liveDataUrl)return;
  // When Live is on, pollLiveRevision already carries pendingNavigate.
  if(liveEnabled)return;
  var probe=liveProbeUrl();
  if(!probe)return;
  fetch(probe,{cache:'no-store'})
    .then(function(res){
      if(!res.ok)throw new Error('navigate probe failed');
      return res.json();
    })
    .then(function(payload){
      handlePendingNavigate(payload&&payload.pendingNavigate);
    })
    .catch(function(){});
}

function beginLiveRefresh(){
  livePhase='refreshing';
  liveError='';
  paintLiveChrome();
}

function endLiveRefreshOk(){
  liveGeneration+=1;
  liveError='';
  livePhase=liveEnabled?'live':'idle';
  paintLiveChrome();
}

function endLiveRefreshError(message){
  liveError=String(message||'refresh failed');
  livePhase='error';
  paintLiveChrome();
}

function markLiveStale(message){
  livePhase='stale';
  liveError=message?String(message):'';
  paintLiveChrome();
}

paintLiveChrome();
if(liveDefault)setLiveEnabled(true);

// Heartbeat: while this page is open it pings the server so the CLI knows the
// window is still in use. When the window closes the pings stop and the server
// self-closes after its idle grace, so the sd vdiff command returns the
// terminal. The browser may hand a shared profile's URL to an existing process
// and let our spawned child exit immediately, so this page-level signal, not
// the child process, is what drives shutdown.
function sendKeepAlive(){
  if(!liveDataUrl)return;
  try{fetch('/keepalive'+location.search,{cache:'no-store',keepalive:true}).catch(function(){});}catch(e){}
}
if(liveDataUrl){
  sendKeepAlive();
  setInterval(sendKeepAlive,15000);
  // Measured: 1000ms matches LIVE_POLL_MS; navigate must not hang the CLI.
  if(!navPollTimer){
    navPollTimer=setInterval(pollAgentNavigate,LIVE_POLL_MS);
    pollAgentNavigate();
  }
}
${live ? `
function signalShutdown(){
  if(!liveDataUrl)return;
  try{if(navigator.sendBeacon('/shutdown'+location.search))return;}catch(e){}
  try{fetch('/shutdown'+location.search,{method:'POST',cache:'no-store',keepalive:true}).catch(function(){});}catch(e){}
}
// WHY: this tells the server to shut down immediately so the terminal returns
// promptly instead of waiting for the ~90s idle grace; the server-side idle
// watchdog stays as the safety net.
window.addEventListener('pagehide',signalShutdown);
// WHY: browser reload fires pagehide and /shutdown. Ctrl+R must refresh /data
// in place so the worker stays up.
document.addEventListener('keydown',function(e){
  if((e.ctrlKey||e.metaKey)&&!e.altKey&&(e.key==='r'||e.key==='R')){
    e.preventDefault();
    refreshData(false);
    return;
  }
});
` : ""}

function refreshData(silent){
  if(!liveDataUrl)return;
  if(refreshInFlight)return;
  blameRequestToken++;
  if(hasUnlockedRecords()){
    markLiveStale('unlock edits before refresh');
    if(!silent)toast('Lock editing before refresh');
    return;
  }
  refreshInFlight=true;
  beginLiveRefresh();
  setLoadingIndicator(true);
  fetch(liveDataUrl,{cache:'no-store'})
    .then(function(res){
      if(!res.ok)throw new Error('refresh failed');
      return res.json();
    })
    .then(function(payload){
      var next=Array.isArray(payload.data)?payload.data:[];
      var nextSignature=JSON.stringify(next);
      var nextRevision=typeof payload.liveRevision==='number'?payload.liveRevision:liveServerRevision;
      if(perfEnabled)clientPerfEvent('data-load',{source:'client',recordCount:next.length});
      var revisionAdvanced=nextRevision!==liveServerRevision;
      liveServerRevision=nextRevision;
      if(nextSignature!==dataSignature){
        setData(next,{preserveActive:true});
        // Manual refresh toasts; quiet Live apply stays chrome-only via status.
        if(!silent)toast('Updated');
      }else{
        // Unchanged refresh preserves any cached active file body. It only
        // lazily fetches the active file if it was never loaded.
        if(liveFileUrl&&activeFile&&!activeMergePath&&!recordHasBody(activeFile)&&!loadedFiles[fileKey(activeFile)]){
          renderReviewStream();
        }
        if(!silent&&!revisionAdvanced)toast('No changes');
      }
      endLiveRefreshOk();
    })
    .catch(function(err){
      endLiveRefreshError(err&&err.message?err.message:'refresh failed');
      if(!silent)toast('Refresh failed');
    })
    .finally(function(){refreshInFlight=false;setLoadingIndicator(false);});
}

function fileKey(f){
  return String(f.cl||'default')+'\\n'+String(f.path||'');
}

function hasUnlockedRecords(){
  return files.some(isRecordEditUnlocked);
}

function renderFileEditLock(f){
  var state=fileEditState(f);
  var readOnly=state==='read-only';
  var btn=document.createElement('button');
  btn.className='file-edit-lock';
  btn.type='button';
  btn.setAttribute('data-file-edit-lock','');
  btn.setAttribute('data-edit-state',state);
  btn.disabled=readOnly;
  btn.setAttribute('aria-label',readOnly?'Read-only record':(state==='unlocked'?'Lock editing':'Unlock editing'));
  btn.title=readOnly?'Read-only record':(state==='unlocked'?'Lock editing':'Unlock editing');
  btn.innerHTML=state==='unlocked'
    ?'<svg class="file-edit-lock-icon" viewBox="0 0 16 16" aria-hidden="true"><rect x="3" y="7" width="10" height="7" rx="1.5"></rect><path d="M11.5 7V5.5a3.5 3.5 0 0 0-6.4-2"></path></svg>'
    :'<svg class="file-edit-lock-icon" viewBox="0 0 16 16" aria-hidden="true"><rect x="3" y="7" width="10" height="7" rx="1.5"></rect><path d="M4.5 7V5.5a3.5 3.5 0 0 1 7 0V7"></path></svg>';
  btn.addEventListener('click',function(){
    if(readOnly)return;
    var main=document.querySelector('.review-stream-main');
    var scrollTop=main?main.scrollTop:0;
    activeMergePath='';
    activeFile=f;
    activeEl=findFileLink(f);
    editLocks[fileKey(f)]=!isRecordEditUnlocked(f);
    activeEditUnlocked=isRecordEditUnlocked(f);
    updateActiveReviewStreamSelection();
    renderReviewStream();
    var nextMain=document.querySelector('.review-stream-main');
    if(nextMain)nextMain.scrollTop=scrollTop;
  });
  return btn;
}

var viewBtns=document.querySelectorAll('.view-btn');
for(var vi=0;vi<viewBtns.length;vi++){
  (function(btn){
    btn.addEventListener('click',function(){
      viewMode=btn.getAttribute('data-view-mode');
      for(var k=0;k<viewBtns.length;k++)viewBtns[k].classList.remove('active');
      btn.classList.add('active');
      if(activeFile)showFile(activeFile,activeEl);
    });
  })(viewBtns[vi]);
}

var ctx=document.getElementById('ctx-menu');
document.addEventListener('contextmenu',function(e){
  var el=e.target;
  var clEl=el&&el.closest?el.closest('.cl-name,.cl-group-head'):null;
  if(clEl){
    e.preventDefault();
    var clName=clEl.getAttribute('data-cl-name')||'default';
    showCommandMenu(e,[
      {label:'Submit changelist',run:function(){changelistAction('submitCl',clName);}},
      {label:'Revert changelist',run:function(){changelistAction('revertCl',clName);}},
      null,
      {label:'Copy sd submit',cmd:submitClCommand(clName)},
      {label:'Copy sd revert',cmd:revertClCommand(clName)}
    ]);
    return;
  }
  var fileEl=el&&el.closest?el.closest('.cl-file'):null;
  if(fileEl){
    e.preventDefault();
    var fileRecord=fileFromElement(fileEl);
    if(fileRecord&&!selectedFileKeys[fileKey(fileRecord)]){
      selectOnlyFile(fileRecord,fileEl);
    }
    var selection=selectedFiles();
    var filePath=fileEl.getAttribute('data-cl-file');
    var fileCl=fileEl.getAttribute('data-cl')||'default';
    var menuFiles=selection.length>0?selection:(fileRecord?[fileRecord]:[]);
    var revertPaths=menuFiles.length>0?menuFiles.map(function(f){return String(f.path);}):(filePath?[String(filePath)]:[]);
    var items=[
      {label:'Move to CL',submenu:moveFileClItems(menuFiles)},
      {label:revertPaths.length>1?'Revert files':'Revert file',run:function(){revertFiles(revertPaths,revertCommand(fileCl,revertPaths));}},
      null,
      {label:'Copy file path',cmd:filePath}
    ];
    showCommandMenu(e,items);
    return;
  }
  var tr=el&&el.closest?el.closest('[data-context-menu]'):null;
  if(!tr)return;
  e.preventDefault();
  var fp=tr.getAttribute('data-file');
  var cl=tr.getAttribute('data-cl');
  var workLine=tr.getAttribute('data-work-line')||'1';
  showCommandMenu(e,[
    {label:'Move to CL',submenu:moveChunkClItems(fp,workLine)},
    null,
    {label:'Revert file',run:function(){revertFiles([String(fp)],revertCommand(cl,fp));}},
    {label:'Copy sd revert',cmd:'sd revert '+fp}
  ]);
});

function clChoices(){
  var seen={default:true},out=['default'];
  for(var i=0;i<files.length;i++){
    var cl=String(files[i].cl||'default');
    if(!seen[cl]){seen[cl]=true;out.push(cl);}
  }
  return out;
}

function moveFileClItems(selection){
  var items=clChoices().map(function(cl){
    return {label:cl,run:function(){moveFilesToCl(selection,cl);}};
  });
  items.push(null,{label:'New\u2026',run:function(){moveFilesToNewCl(selection);}});
  return items;
}

function moveChunkClItems(fp,line){
  var items=clChoices().map(function(cl){
    return {label:cl,run:function(){moveChunkToCl(fp,line,cl);}};
  });
  items.push(null,{label:'New\u2026',run:function(){moveChunkToNewCl(fp,line);}});
  return items;
}

function moveFilesToNewCl(selection){
  var cl=promptForCl();
  if(!cl||selection.length===0)return;
  moveFilesToCl(selection,cl);
}

function moveFilesToCl(selection,cl){
  if(!cl||selection.length===0)return;
  var filesToMove=selection.map(function(f){return String(f.path);});
  if(liveActionUrl){
    executeAction({action:'assign',cl:cl,files:filesToMove});
  }else{
    copyGenerated('sd assign -c '+q(cl)+' '+filesToMove.map(q).join(' '));
  }
}

function moveChunkToNewCl(fp,line){
  var cl=promptForCl();
  if(!cl)return;
  moveChunkToCl(fp,line,cl);
}

function moveChunkToCl(fp,line,cl){
  if(!cl)return;
  if(liveActionUrl){
    executeAction({action:'chunk',cl:cl,file:String(fp),line:Number(line)});
  }else{
    var spec=q(String(fp)+':'+line+'-'+line);
    copyGenerated(cl==='default'?'sd chunk -d '+spec:'sd chunk -c '+q(cl)+' '+spec);
  }
}

function promptForCl(){
  var cl=window.prompt('New changelist name');
  return cl?cl.trim():'';
}

function revertFiles(paths,fallbackCommand){
  if(paths.length===0)return;
  var label=paths.length===1?paths[0]:paths.length+' files';
  if(!window.confirm('Revert '+label+'?'))return;
  if(liveActionUrl){
    executeAction({action:'revert',files:paths});
  }else{
    copyGenerated(fallbackCommand);
  }
}

function changelistAction(action,cl){
  var label=action==='submitCl'?'submit':'revert';
  if(!window.confirm(label.charAt(0).toUpperCase()+label.slice(1)+' changelist '+cl+'?'))return;
  if(liveActionUrl){
    executeAction({action:action,cl:cl});
  }else{
    copyGenerated(action==='submitCl'?submitClCommand(cl):revertClCommand(cl));
  }
}

function executeAction(action){
  if(hasUnlockedRecords()||isRecordReadOnly(activeFile)){
    toast(hasUnlockedRecords()?'Lock editing before action':'Read-only record');
    return;
  }
  fetch(liveActionUrl,{
    method:'POST',
    headers:{'Content-Type':'application/json'},
    body:JSON.stringify(action)
  })
    .then(function(res){return res.json().then(function(payload){return {res:res,payload:payload};});})
    .then(function(result){
      if(!result.res.ok||!result.payload.ok)throw new Error(result.payload&&result.payload.error?result.payload.error:'Action failed');
      setData(result.payload.data,{preserveActive:true});
      toast('Done');
    })
    .catch(function(err){toast(err&&err.message?err.message:'Action failed');});
}

function revertCommand(cl,paths){
  var list=Array.isArray(paths)?paths:[paths];
  var joined=list.map(q).join(' ');
  // A multi-select can span changelists, so only a single path can carry -c.
  return list.length===1&&cl&&cl!=='default'?'sd revert -c '+q(cl)+' '+joined:'sd revert '+joined;
}

function submitClCommand(cl){
  return 'sd submit -c '+q(cl);
}

function revertClCommand(cl){
  return 'sd revert -a -c '+q(cl);
}

function showCommandMenu(e,items){
  ctx.innerHTML='';
  for(var ii=0;ii<items.length;ii++){
    var item=items[ii];
    if(!item){var hr=document.createElement('hr');ctx.appendChild(hr);continue;}
    var row=document.createElement('div');
    row.className='menu-item'+(item.submenu?' has-submenu':'');
    var b=document.createElement('button');
    b.textContent=item.label;
    (function(menuItem){
      b.addEventListener('click',function(){
        if(menuItem.submenu)return;
        if(menuItem.run)menuItem.run();
        else{copy(menuItem.cmd);toast('Copied');}
        ctx.style.display='none';
      });
    })(item);
    row.appendChild(b);
    if(item.submenu){
      var sub=document.createElement('div');
      sub.className='submenu';
      appendMenuItems(sub,item.submenu);
      row.appendChild(sub);
    }
    ctx.appendChild(row);
  }
  ctx.style.display='block';
  ctx.style.left=Math.min(e.clientX,window.innerWidth-190)+'px';
  ctx.style.top=Math.min(e.clientY,window.innerHeight-130)+'px';
}

function appendMenuItems(parent,items){
  for(var ii=0;ii<items.length;ii++){
    var item=items[ii];
    if(!item){var hr=document.createElement('hr');parent.appendChild(hr);continue;}
    var b=document.createElement('button');
    b.textContent=item.label;
    (function(menuItem){
      b.addEventListener('click',function(){
        if(menuItem.run)menuItem.run();
        else{copy(menuItem.cmd);toast('Copied');}
        ctx.style.display='none';
      });
    })(item);
    parent.appendChild(b);
  }
}
document.addEventListener('click',function(){ctx.style.display='none';});
document.addEventListener('keydown',function(e){
  if(e.key==='Escape'){
    ctx.style.display='none';
    var searchEl=document.getElementById('file-search');
    if(searchEl&&document.activeElement===searchEl&&fileFilterQuery){
      fileFilterQuery='';
      searchEl.value='';
      applyFileFilter();
      updateReviewCompleteness();
      e.preventDefault();
    }
    return;
  }
  var tag=e.target&&e.target.tagName?String(e.target.tagName).toLowerCase():'';
  if(tag==='input'||tag==='textarea'||(e.target&&e.target.isContentEditable)){
    if(e.key==='/'&&tag!=='input'&&tag!=='textarea'){/* keep */}
    else return;
  }
  if(e.key==='/'&&!e.ctrlKey&&!e.metaKey&&!e.altKey){
    var focusSearch=document.getElementById('file-search');
    if(focusSearch){focusSearch.focus();focusSearch.select();e.preventDefault();}
    return;
  }
  if(e.key==='j'||e.key==='J'){navigateReviewStreamFile(1);e.preventDefault();return;}
  if(e.key==='k'||e.key==='K'){navigateReviewStreamFile(-1);e.preventDefault();return;}
  if(e.key==='n'||e.key==='ArrowDown'&&e.altKey){navigateReviewStreamHunk(1);e.preventDefault();return;}
  if(e.key==='p'||e.key==='ArrowUp'&&e.altKey){navigateReviewStreamHunk(-1);e.preventDefault();return;}
  // Shift+A posts a waiting agent task through /note (bound soda sessions only).
  if((e.key==='A'||(e.key==='a'&&e.shiftKey))&&!e.ctrlKey&&!e.metaKey&&!e.altKey){
    promptReviewNote();
    e.preventDefault();
    return;
  }
});
var liveThreadsUrl=location.protocol.indexOf('http')===0?'/threads'+location.search:'';
var reviewThreads=[];
var reviewThreadRev=0;
var selectedThreadId='';
var threadPanelOpen=false;
var threadShowResolved=false;
var threadShowAbandoned=false;
var threadDraftAnchor=null;
var threadFetchInFlight=false;

function currentReviewNoteAnchor(){
  var file=activeFile&&activeFile.path?String(activeFile.path):'';
  var line;
  if(activeHunkEl){
    var raw=activeHunkEl.getAttribute('data-work-line')
      ||activeHunkEl.getAttribute('data-line')
      ||activeHunkEl.getAttribute('data-new-line')
      ||activeHunkEl.getAttribute('data-ln-new')
      ||'';
    if(raw){
      var parsed=Number(raw);
      if(Number.isInteger(parsed)&&parsed>0)line=parsed;
    }
  }
  return {file:file,line:line};
}

function threadStatusClass(t){
  if(!t)return 'st-active';
  if(t.status==='resolved')return 'st-resolved';
  if(t.status==='abandoned')return 'st-abandoned';
  if(t.queue==='claimed')return 'st-claimed';
  if(t.queue==='waiting'||t.needsAgent)return 'st-waiting';
  return 'st-active';
}

function threadVisible(t){
  if(!t)return false;
  if(t.status==='resolved')return threadShowResolved;
  if(t.status==='abandoned')return threadShowAbandoned;
  return true;
}

function openThreadPanel(opts){
  var panel=document.getElementById('thread-panel');
  if(!panel)return;
  threadPanelOpen=true;
  panel.hidden=false;
  panel.classList.add('open');
  if(opts&&opts.threadId)selectedThreadId=String(opts.threadId);
  if(opts&&opts.draftAnchor)threadDraftAnchor=opts.draftAnchor;
  paintThreadPanel();
  refreshReviewThreads(true);
}

function closeThreadPanel(){
  var panel=document.getElementById('thread-panel');
  if(!panel)return;
  threadPanelOpen=false;
  panel.classList.remove('open');
  // Keep in DOM for transitions but hide from a11y when shut.
  setTimeout(function(){
    if(!threadPanelOpen)panel.hidden=true;
  },160);
}

function promptReviewNote(){
  if(!liveNoteUrl){
    toast('Notes need a live vdiff session');
    return;
  }
  var anchor=currentReviewNoteAnchor();
  threadDraftAnchor=anchor.file?anchor:null;
  selectedThreadId='';
  openThreadPanel({draftAnchor:threadDraftAnchor});
  var input=document.getElementById('thread-composer-input');
  if(input){
    input.focus();
    input.placeholder=anchor.file
      ?('Note on '+(anchor.file)+(anchor.line?(':'+anchor.line):'')+'\u2026')
      :'Write a note\u2026';
  }
}

function refreshReviewThreads(force){
  if(!liveThreadsUrl)return;
  if(threadFetchInFlight&&!force)return;
  threadFetchInFlight=true;
  fetch(liveThreadsUrl,{cache:'no-store'})
    .then(function(res){return res.json().then(function(json){return {res:res,json:json};});})
    .then(function(result){
      threadFetchInFlight=false;
      if(!result.json||!result.json.ok||!result.json.data)return;
      var data=result.json.data;
      reviewThreads=Array.isArray(data.threads)?data.threads:[];
      if(typeof data.threadRev==='number')reviewThreadRev=data.threadRev;
      paintThreadChrome();
      paintThreadChips();
      if(threadPanelOpen)paintThreadPanel();
    })
    .catch(function(){threadFetchInFlight=false;});
}

function paintThreadChrome(){
  var badge=document.getElementById('thread-badge');
  var active=0,waiting=0,navigable=0;
  for(var i=0;i<reviewThreads.length;i++){
    var t=reviewThreads[i];
    if(threadVisible(t)){
      var file=t.anchor&&t.anchor.file?String(t.anchor.file):'';
      var line=t.anchor&&t.anchor.line!=null?String(t.anchor.line):'';
      if(file&&line)navigable++;
    }
    if(t&&t.status==='active'){
      active++;
      if(t.queue==='waiting'||t.needsAgent)waiting++;
    }
  }
  var prevThread=document.querySelector('[data-review-stream-prev-thread]');
  var nextThread=document.querySelector('[data-review-stream-next-thread]');
  var navOff=!navigable;
  if(prevThread)prevThread.disabled=navOff;
  if(nextThread)nextThread.disabled=navOff;
  if(!badge)return;
  if(!active){
    badge.className='';
    badge.textContent='0';
    return;
  }
  badge.className='on'+(waiting?' warn':'');
  badge.textContent=String(active);
  badge.title=waiting?(waiting+' waiting \xB7 '+active+' active'):(active+' active thread'+(active===1?'':'s'));
}

function findThreadById(id){
  for(var i=0;i<reviewThreads.length;i++){
    if(String(reviewThreads[i].taskId||reviewThreads[i].threadId)===String(id))return reviewThreads[i];
  }
  return null;
}

function paintThreadChips(){
  var old=document.querySelectorAll('.thread-chip');
  for(var o=0;o<old.length;o++)old[o].parentNode&&old[o].parentNode.removeChild(old[o]);
  var byKey={};
  for(var i=0;i<reviewThreads.length;i++){
    var t=reviewThreads[i];
    if(!threadVisible(t))continue;
    var file=t.anchor&&t.anchor.file?String(t.anchor.file):'';
    var line=t.anchor&&t.anchor.line!=null?String(t.anchor.line):'';
    if(!file||!line)continue;
    var key=file+'\\0'+line;
    if(!byKey[key])byKey[key]=[];
    byKey[key].push(t);
  }
  Object.keys(byKey).forEach(function(key){
    var parts=key.split('\\0');
    var file=parts[0],line=parts[1];
    var rows=document.querySelectorAll('tr[data-file][data-work-line],tr[data-file][data-line]');
    for(var r=0;r<rows.length;r++){
      var row=rows[r];
      if(String(row.getAttribute('data-file')||'')!==file)continue;
      var rowLine=row.getAttribute('data-work-line')||row.getAttribute('data-line')||'';
      if(String(rowLine)!==line)continue;
      var ln=row.querySelector('td.ln')||row;
      if(getComputedStyle(ln).position==='static')ln.style.position='relative';
      var group=byKey[key];
      var chip=document.createElement('button');
      chip.type='button';
      chip.className='thread-chip '+(group.length>1?'multi ':'')+threadStatusClass(group[0]);
      chip.textContent=group.length>1?String(group.length):'\u2022';
      chip.title=group.length+' thread'+(group.length===1?'':'s')+' on this line';
      chip.setAttribute('data-thread-chip',group[0].taskId||group[0].threadId||'');
      (function(threads){
        chip.addEventListener('click',function(ev){
          ev.preventDefault();
          ev.stopPropagation();
          selectedThreadId=String(threads[0].taskId||threads[0].threadId||'');
          threadDraftAnchor=null;
          openThreadPanel({threadId:selectedThreadId});
        });
      })(group);
      ln.appendChild(chip);
    }
  });
  paintThreadAddButtons();
}

function paintThreadAddButtons(){
  var old=document.querySelectorAll('.thread-add');
  for(var o=0;o<old.length;o++)old[o].parentNode&&old[o].parentNode.removeChild(old[o]);
  var rows=document.querySelectorAll('tr[data-file][data-work-line],tr[data-file][data-line]');
  for(var r=0;r<rows.length;r++){
    (function(row){
      var ln=row.querySelector('td.ln');
      if(!ln||ln.querySelector('.thread-chip'))return;
      if(getComputedStyle(ln).position==='static')ln.style.position='relative';
      var btn=document.createElement('button');
      btn.type='button';
      btn.className='thread-add';
      btn.title='Add note';
      btn.setAttribute('aria-label','Add note');
      btn.textContent='+';
      btn.addEventListener('click',function(ev){
        ev.preventDefault();
        ev.stopPropagation();
        activateReviewStreamHunk(row);
        promptReviewNote();
      });
      ln.appendChild(btn);
    })(rows[r]);
  }
}

function paintThreadPanel(){
  var list=document.getElementById('thread-list');
  var empty=document.getElementById('thread-detail-empty');
  var transcript=document.getElementById('thread-transcript');
  var actions=document.getElementById('thread-actions');
  var composer=document.getElementById('thread-composer');
  if(!list||!empty||!transcript||!actions||!composer)return;
  list.innerHTML='';
  var visible=[];
  for(var i=0;i<reviewThreads.length;i++){
    if(threadVisible(reviewThreads[i]))visible.push(reviewThreads[i]);
  }
  visible.sort(function(a,b){
    return String(b.updatedAt||'').localeCompare(String(a.updatedAt||''));
  });
  for(var v=0;v<visible.length;v++){
    (function(t){
      var id=String(t.taskId||t.threadId||'');
      var li=document.createElement('li');
      if(id&&id===String(selectedThreadId))li.className='active';
      var meta=document.createElement('div');
      meta.className='t-meta';
      var anchorBits=[];
      if(t.anchor&&t.anchor.file)anchorBits.push(String(t.anchor.file)+(t.anchor.line!=null?(':'+t.anchor.line):''));
      anchorBits.push(String(t.status||'active'));
      if(t.queue)anchorBits.push(String(t.queue));
      meta.textContent=anchorBits.join(' \xB7 ');
      var body=document.createElement('div');
      body.className='t-body';
      body.textContent=String(t.lastMessage||t.body||'');
      li.appendChild(meta);li.appendChild(body);
      li.addEventListener('click',function(){
        selectedThreadId=id;
        threadDraftAnchor=null;
        paintThreadPanel();
      });
      list.appendChild(li);
    })(visible[v]);
  }
  var selected=selectedThreadId?findThreadById(selectedThreadId):null;
  if(!selected&&!threadDraftAnchor){
    empty.hidden=false;
    empty.textContent=visible.length?'Select a thread.':'Select a line (Shift+A) or a chip to start a thread.';
    transcript.hidden=true;transcript.innerHTML='';
    actions.hidden=true;
    composer.hidden=false;
    return;
  }
  empty.hidden=true;
  composer.hidden=false;
  if(!selected){
    transcript.hidden=true;transcript.innerHTML='';
    actions.hidden=true;
    empty.hidden=false;
    empty.textContent=threadDraftAnchor&&threadDraftAnchor.file
      ?('New thread on '+threadDraftAnchor.file+(threadDraftAnchor.line!=null?(':'+threadDraftAnchor.line):''))
      :'New thread';
    return;
  }
  transcript.hidden=false;
  transcript.innerHTML='';
  var msgs=Array.isArray(selected.messages)?selected.messages:[];
  for(var m=0;m<msgs.length;m++){
    var msg=msgs[m];
    var el=document.createElement('div');
    el.className='thread-msg role-'+(msg.role==='agent'?'agent':'human');
    var head=document.createElement('div');
    head.className='m-head';
    var role=String(msg.role||'human');
    var actor=String(msg.actor||'');
    var ts=String(msg.ts||'');
    var parts=[role];
    if(actor&&actor!==role) parts.push(actor);
    if(ts) parts.push(ts);
    head.textContent=parts.join(' \xB7 ');
    var mb=document.createElement('div');
    mb.className='m-body';
    mb.textContent=String(msg.body||'');
    el.appendChild(head);el.appendChild(mb);
    transcript.appendChild(el);
  }
  actions.hidden=selected.status!=='active';
}

function postReviewThreadAction(payload){
  if(!liveNoteUrl){
    toast('Notes need a live vdiff session');
    return Promise.reject(new Error('no note url'));
  }
  return fetch(liveNoteUrl,{
    method:'POST',
    headers:{'Content-Type':'application/json'},
    body:JSON.stringify(payload),
    cache:'no-store'
  }).then(function(res){return res.json().then(function(json){return {res:res,json:json};});})
    .then(function(result){
      if(!result.json||!result.json.ok){
        toast((result.json&&result.json.error)?String(result.json.error):'Note failed');
        throw new Error('note failed');
      }
      var data=result.json.data||{};
      if(typeof data.threadRev==='number')reviewThreadRev=data.threadRev;
      if(data.taskId)selectedThreadId=String(data.taskId);
      threadDraftAnchor=null;
      var input=document.getElementById('thread-composer-input');
      if(input)input.value='';
      toast(payload.action==='resolve'?'Resolved':payload.action==='abandon'?'Abandoned':('Noted '+String(data.taskId||'task')));
      refreshReviewThreads(true);
      return data;
    });
}

function sendThreadComposer(){
  var input=document.getElementById('thread-composer-input');
  var body=input?String(input.value||'').trim():'';
  if(!body){
    toast('Note text required');
    return;
  }
  var payload={body:body,actor:'human',action:'note'};
  if(selectedThreadId){
    payload.taskId=selectedThreadId;
  }else{
    var anchor=threadDraftAnchor||currentReviewNoteAnchor();
    if(anchor&&anchor.file)payload.file=anchor.file;
    if(anchor&&anchor.line)payload.line=anchor.line;
  }
  postReviewThreadAction(payload).catch(function(){});
}

(function bindThreadPanel(){
  var badge=document.getElementById('thread-badge');
  var closeBtn=document.getElementById('thread-panel-close');
  var newBtn=document.getElementById('thread-panel-new');
  var sendBtn=document.getElementById('thread-composer-send');
  var resolveBtn=document.getElementById('thread-resolve');
  var abandonBtn=document.getElementById('thread-abandon');
  var showResolved=document.getElementById('thread-show-resolved');
  var showAbandoned=document.getElementById('thread-show-abandoned');
  var input=document.getElementById('thread-composer-input');
  if(badge)badge.addEventListener('click',function(){openThreadPanel({});});
  if(closeBtn)closeBtn.addEventListener('click',closeThreadPanel);
  if(newBtn)newBtn.addEventListener('click',function(){promptReviewNote();});
  if(sendBtn)sendBtn.addEventListener('click',sendThreadComposer);
  if(resolveBtn)resolveBtn.addEventListener('click',function(){
    if(!selectedThreadId)return;
    postReviewThreadAction({action:'resolve',taskId:selectedThreadId,actor:'human'}).catch(function(){});
  });
  if(abandonBtn)abandonBtn.addEventListener('click',function(){
    if(!selectedThreadId)return;
    postReviewThreadAction({action:'abandon',taskId:selectedThreadId,actor:'human'}).catch(function(){});
  });
  if(showResolved)showResolved.addEventListener('change',function(){
    threadShowResolved=!!showResolved.checked;
    paintThreadChips();
    paintThreadPanel();
  });
  if(showAbandoned)showAbandoned.addEventListener('change',function(){
    threadShowAbandoned=!!showAbandoned.checked;
    paintThreadChips();
    paintThreadPanel();
  });
  if(input)input.addEventListener('keydown',function(e){
    if((e.ctrlKey||e.metaKey)&&e.key==='Enter'){
      e.preventDefault();
      sendThreadComposer();
    }
  });
  if(liveThreadsUrl)refreshReviewThreads(true);
})();
(function bindFileSearch(){
  var searchEl=document.getElementById('file-search');
  if(!searchEl)return;
  searchEl.addEventListener('input',function(){
    fileFilterQuery=String(searchEl.value||'');
    applyFileFilter();
    updateReviewCompleteness();
  });
})();

function copy(t){if(navigator.clipboard)navigator.clipboard.writeText(t).catch(function(){});}
function copyGenerated(t){if(!t)return;copy(t);toast('Copied');}
function q(v){
  var s=String(v||'');
  return /^[A-Za-z0-9_./:-]+$/.test(s)?s:'"'+s.replace(/"/g,'\\"')+'"';
}
function toast(msg){
  var el=document.getElementById('toast');
  el.textContent=msg;el.className='on';
  setTimeout(function(){el.className='';},2000);
}
function esc(v){
  return String(v==null?'':v).replace(/[&<>"']/g,function(c){
    return c==='&'?'&amp;':c==='<'?'&lt;':c==='>'?'&gt;':c==='"'?'&quot;':'&#39;';
  });
}
function renderSourceList(sources){
  var listEl=document.getElementById('history-list');
  if(!listEl)return;
  if(!sources.length){listEl.innerHTML='<div class="hist-empty">No submitted history</div>';return;}
  listEl.innerHTML='';
  sources.forEach(function(src,idx){
    var id=String(src.id||'');
    var item=document.createElement('div');
    item.className='hist-item'+(id===activeSourceId?' active':'');
    item.setAttribute('data-vdiff-history-item',id);
    var desc=document.createElement('div');
    desc.className='hist-item-desc';
    desc.textContent='#'+idx+'  '+String(src.label||id);
    var metaEl=document.createElement('div');
    metaEl.className='hist-item-meta';
    var shortId=id?id.slice(0,10):'';
    var when=src.date?String(src.date):'';
    var who=src.user?String(src.user):'';
    metaEl.textContent=[shortId,when,who].filter(function(part){return part;}).join('  ');
    item.appendChild(desc);item.appendChild(metaEl);
    (function(sid,el){el.addEventListener('click',function(){selectSource(sid,el);});})(id,item);
    listEl.appendChild(item);
  });
}
function loadSources(){
  if(!liveSourcesUrl)return;
  fetch(liveSourcesUrl,{cache:'no-store'})
    .then(function(res){if(!res.ok)throw new Error('sources failed');return res.json();})
    .then(function(payload){
      var list=payload&&payload.ok&&Array.isArray(payload.data)?payload.data:[];
      renderSourceList(list);
    })
    .catch(function(){
      var listEl=document.getElementById('history-list');
      if(listEl)listEl.innerHTML='<div class="hist-empty">History unavailable</div>';
    });
}
function selectSource(id,el){
  if(!liveSourceUrl||!id)return;
  // A monotonically increasing token so a slow older /source response can never
  // overwrite the diff pane after a newer selection has been made.
  var gen=++sourceGen;
  activeSourceId=String(id);
  var items=document.querySelectorAll('.hist-item');
  for(var i=0;i<items.length;i++){items[i].classList.toggle('active',items[i]===el);}
  showSourceLoading();
  fetch(liveSourceUrl+'&id='+encodeURIComponent(String(id)),{cache:'no-store'})
    .then(function(res){return res.json();})
    .then(function(payload){
      if(gen!==sourceGen)return;
      if(!payload||!payload.ok){showSourceError(payload&&payload.error?String(payload.error):'Could not load commit');return;}
      var records=Array.isArray(payload.data)?payload.data:[];
      setData(records,{preserveActive:false});
    })
    .catch(function(){if(gen===sourceGen)showSourceError('Could not load commit');});
}
function showSourceLoading(){
  var pane=document.getElementById('pane-content');
  if(pane)pane.innerHTML='<div id="empty" data-source-state="loading">Loading commit\u2026</div>';
}
function showSourceError(msg){
  var pane=document.getElementById('pane-content');
  if(pane)pane.innerHTML='<div id="empty" data-source-state="error">'+esc(msg||'Could not load commit')+'</div>';
}
// ---- collapse + drag-resize + persistence ----
// Layout persists to a small state file under .sd/ through the /layout endpoint,
// never to browser storage, so the same collapse state and widths come back on
// the next launch even in a fresh browser profile.
var DEFAULT_HIST=240,DEFAULT_FILES=260,MIN_W=130,MAX_W=520,RAIL_W=34,DRAG_THRESH=4;
var ui={histCollapsed:false,filesCollapsed:false,histW:DEFAULT_HIST,filesW:DEFAULT_FILES};
function applyUi(){
  document.body.classList.toggle('hist-collapsed',!!ui.histCollapsed);
  document.body.classList.toggle('files-collapsed',!!ui.filesCollapsed);
  document.body.style.setProperty('--histW',(ui.histCollapsed?RAIL_W:ui.histW)+'px');
  document.body.style.setProperty('--filesW',(ui.filesCollapsed?RAIL_W:ui.filesW)+'px');
  var ht=document.getElementById('hist-tab');if(ht)ht.textContent=ui.histCollapsed?'\u203A':'\u2039';
  var ft=document.getElementById('files-tab');if(ft)ft.textContent=ui.filesCollapsed?'\u203A':'\u2039';
}
function saveUi(){
  if(!liveLayoutUrl)return;
  var body=JSON.stringify(ui);
  // The layout server is a detached worker, so a plain fetch fired right before
  // the window closes can be aborted mid-flight and the last collapse/expand is
  // lost. sendBeacon and keepalive both guarantee delivery during page teardown.
  if(navigator.sendBeacon){
    try{if(navigator.sendBeacon(liveLayoutUrl,new Blob([body],{type:'application/json'})))return;}catch(e){}
  }
  fetch(liveLayoutUrl,{method:'POST',headers:{'Content-Type':'application/json'},body:body,cache:'no-store',keepalive:true}).catch(function(){});
}
function loadLayout(){
  if(!liveLayoutUrl)return;
  fetch(liveLayoutUrl,{cache:'no-store'})
    .then(function(res){return res.json();})
    .then(function(payload){if(payload&&payload.ok&&payload.data)Object.assign(ui,payload.data);applyUi();})
    .catch(function(){});
}
// The whole gutter is interactive: a plain click collapses the pane, a drag past
// a small threshold resizes it, so collapse works anywhere on the border and not
// only on the chevron.
function bindGutter(which){
  var gutter=document.getElementById(which==='hist'?'hist-gutter':'files-gutter');
  if(!gutter)return;
  gutter.addEventListener('mousedown',function(e){
    if(which==='hist'?ui.histCollapsed:ui.filesCollapsed)return;
    e.preventDefault();
    var startX=e.clientX,dragging=false;
    var col=document.getElementById(which==='hist'?'col-history':'col-files');
    var left=col?col.getBoundingClientRect().left:0;
    function move(ev){
      if(!dragging&&Math.abs(ev.clientX-startX)>DRAG_THRESH){dragging=true;gutter.classList.add('dragging');}
      if(!dragging)return;
      var w=Math.max(MIN_W,Math.min(MAX_W,Math.round(ev.clientX-left)));
      if(which==='hist')ui.histW=w;else ui.filesW=w;
      document.body.style.setProperty(which==='hist'?'--histW':'--filesW',w+'px');
    }
    function up(){
      document.removeEventListener('mousemove',move);
      document.removeEventListener('mouseup',up);
      if(dragging){gutter.classList.remove('dragging');saveUi();}
      else{if(which==='hist')ui.histCollapsed=true;else ui.filesCollapsed=true;applyUi();saveUi();}
    }
    document.addEventListener('mousemove',move);
    document.addEventListener('mouseup',up);
  });
}
function bindLayoutControls(){
  bindGutter('hist');bindGutter('files');
  var hr=document.getElementById('hist-rail');
  if(hr)hr.addEventListener('click',function(){ui.histCollapsed=false;applyUi();saveUi();});
  var fr=document.getElementById('files-rail');
  if(fr)fr.addEventListener('click',function(){ui.filesCollapsed=false;applyUi();saveUi();});
}
function loadInitial(){
  document.getElementById('pane-content').innerHTML='<div id="empty">Loading diff\u2026</div>';
  fetch(liveDataUrl,{cache:'no-store'})
    .then(function(res){if(!res.ok)throw new Error('load failed');return res.json();})
    .then(function(payload){
      var next=Array.isArray(payload.data)?payload.data:[];
      if(perfEnabled)clientPerfEvent('data-load',{source:'client',recordCount:next.length});
      setData(next,{preserveActive:false});
    })
    .catch(function(){document.getElementById('pane-content').innerHTML='<div id="empty">Could not load diff data</div>';});
}
setData(JSON.parse(document.getElementById('sd-vdiff-data').textContent||'[]'),{preserveActive:false});
// Shell-first: in live server mode the page is served as an empty shell so it
// paints instantly, then pulls the diff from /data. Static --html exports inline
// their data, so files is already populated and the fetch is skipped.
if(liveDataUrl&&files.length===0){
  loadInitial();
}
if(historyMode&&liveSourcesUrl){
  loadSources();
}
if(historyMode||document.getElementById('files-gutter')){
  bindLayoutControls();
  applyUi();
  if(liveLayoutUrl){
    loadLayout();
  }
}
})();
</script>
</body>
</html>
`;
}
function escapeHtml(value) {
  return value.replace(/[&<>"']/g, (ch) => {
    switch (ch) {
      case "&":
        return "&amp;";
      case "<":
        return "&lt;";
      case ">":
        return "&gt;";
      case '"':
        return "&quot;";
      default:
        return "&#39;";
    }
  });
}
function escapeJsonForHtml(value) {
  return value.replace(/</g, "\\u003c").replace(/>/g, "\\u003e").replace(/&/g, "\\u0026");
}

// src/vdiff/server.ts
import http from "node:http";
import { randomBytes } from "node:crypto";
import path from "node:path";

// src/review/fsWatch.ts
var REVIEW_FS_WATCH_DEFAULT_DEBOUNCE_MS = 150;
function createReviewFsWatch(options) {
  const debounceMs = options.debounceMs ?? REVIEW_FS_WATCH_DEFAULT_DEBOUNCE_MS;
  const watch = options.watch ?? defaultWatch;
  let closed = false;
  let timer;
  let pendingReason = "change";
  const closers = [];
  const flush = () => {
    timer = void 0;
    if (closed) {
      return;
    }
    options.onChange(pendingReason);
  };
  const schedule = (reason) => {
    if (closed) {
      return;
    }
    pendingReason = reason;
    if (timer) {
      clearTimeout(timer);
    }
    timer = setTimeout(flush, debounceMs);
  };
  for (const root of options.roots) {
    try {
      closers.push(
        watch(root, (event, filename) => {
          const name = filename ? String(filename) : "";
          schedule(name ? `${event}:${name}` : event);
        })
      );
    } catch {
    }
  }
  return {
    close() {
      if (closed) {
        return;
      }
      closed = true;
      if (timer) {
        clearTimeout(timer);
        timer = void 0;
      }
      for (const closer of closers) {
        try {
          closer.close();
        } catch {
        }
      }
    }
  };
}
function defaultWatch(root, onEvent) {
  const watcher = fs.watch(root, { recursive: true }, (event, filename) => {
    onEvent(event, filename === void 0 || filename === null ? null : String(filename));
  });
  return {
    close() {
      watcher.close();
    }
  };
}

// src/vdiff/server.ts
var LAYOUT_FILE = "vdiff-layout.json";
var LAYOUT_MIN_W = 130;
var LAYOUT_MAX_W = 520;
var DEFAULT_LAYOUT = { histCollapsed: false, filesCollapsed: false, histW: 240, filesW: 260 };
function clampWidth(value, fallback) {
  const n = isRuntimeNumber(value) && Number.isFinite(value) ? value : Number(value);
  if (!Number.isFinite(n)) {
    return fallback;
  }
  return Math.max(LAYOUT_MIN_W, Math.min(LAYOUT_MAX_W, Math.round(n)));
}
function sanitizeLayout(base, partial) {
  return {
    histCollapsed: "histCollapsed" in partial ? Boolean(partial.histCollapsed) : base.histCollapsed,
    filesCollapsed: "filesCollapsed" in partial ? Boolean(partial.filesCollapsed) : base.filesCollapsed,
    histW: "histW" in partial ? clampWidth(partial.histW, base.histW) : base.histW,
    filesW: "filesW" in partial ? clampWidth(partial.filesW, base.filesW) : base.filesW
  };
}
function readVdiffLayout(stateDir) {
  try {
    const raw = fs.readFileSync(path.join(stateDir, LAYOUT_FILE), "utf8");
    const parsed = JSON.parse(raw);
    if (parsed && isObjectOrNull(parsed) && !Array.isArray(parsed)) {
      return sanitizeLayout(DEFAULT_LAYOUT, parsed);
    }
  } catch {
  }
  return { ...DEFAULT_LAYOUT };
}
function writeVdiffLayout(stateDir, partial) {
  const next = sanitizeLayout(readVdiffLayout(stateDir), partial);
  fs.mkdirSync(stateDir, { recursive: true });
  fs.writeFileSync(path.join(stateDir, LAYOUT_FILE), JSON.stringify(next), "utf8");
  return next;
}
var DEFAULT_IDLE_GRACE_MS = 9e4;
var DEFAULT_IDLE_CHECK_MS = 5e3;
async function startVdiffServer(getRecords, handleAction, options) {
  const token = randomBytes(16).toString("hex");
  const host = "127.0.0.1";
  const perf = isRuntimeBoolean(options?.perf) ? options.perf ? createPerfSink({ enabled: true }) : void 0 : options?.perf;
  const perfEnabled = Boolean(perf);
  let armed = false;
  let lastSeen = Date.now();
  let watchdog;
  let liveRevision = 0;
  let pendingNavigate = null;
  let fsWatch;
  const markActivity = () => {
    armed = true;
    lastSeen = Date.now();
  };
  const resolvePendingNavigate = () => {
    if (pendingNavigate) {
      return pendingNavigate;
    }
    return options?.getPendingNavigate?.() ?? null;
  };
  if (options?.watchRoots?.length) {
    fsWatch = createReviewFsWatch({
      roots: options.watchRoots,
      onChange() {
        liveRevision += 1;
      }
    });
  }
  let stopWatchdog = () => {
  };
  async function handleShutdown(req, res) {
    if (req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    writeNoContent(res);
    res.once("finish", () => {
      setImmediate(() => {
        stopWatchdog();
        void close(server, { force: true }).then(() => options?.onIdleClose?.());
      });
    });
  }
  async function handlePerf(req, res) {
    if (!perfEnabled) {
      writeText(res, 404, "not found");
      return;
    }
    if (req.method === "GET") {
      if (perf) {
        perf.startSpan("server:/perf");
      }
      try {
        const events = perf?.toJSON().events ?? [];
        writeJson(res, 200, { ok: true, data: events.map((event) => exposePerfEventSource(event)) });
      } finally {
        if (perf) {
          perf.endSpan("server:/perf");
        }
      }
      return;
    }
    if (req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (perf) {
      perf.startSpan("server:/perf");
    }
    try {
      const body = await readJson(req);
      const incoming = body && isObjectOrNull(body) && !Array.isArray(body) ? (
        /* SAFETY: asserted as JsonObject. */
        body
      ) : void 0;
      const events = Array.isArray(incoming?.events) ? incoming.events : [];
      for (const entry of events) {
        if (isRuntimeString(entry)) {
          perf?.recordEvent(entry, { source: "client" });
          continue;
        }
        if (entry && isObjectOrNull(entry) && !Array.isArray(entry)) {
          const event = (
            /* SAFETY: asserted as JsonObject. */
            entry
          );
          const name = isRuntimeString(event.name) ? event.name : void 0;
          if (!name) {
            continue;
          }
          const source = isRuntimeString(event.source) ? event.source : "client";
          const payload = event.payload;
          perf?.recordEvent(name, withClientSource(payload, source));
        }
      }
      writeJson(res, 200, { ok: true });
    } finally {
      if (perf) {
        perf.endSpan("server:/perf");
      }
    }
  }
  async function handleActionRoute(req, res) {
    if (req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (!handleAction) {
      writeJson(res, 400, { ok: false, error: "vdiff actions are unavailable for captured diff input" });
      return;
    }
    const records = await handleAction(await readJson(req));
    writeJson(res, 200, { ok: true, data: records });
  }
  async function handleThreads(req, res) {
    if (req.method !== "GET") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (!options?.getThreads) {
      writeJson(res, 400, { ok: false, error: "review threads are unavailable for this session" });
      return;
    }
    try {
      const data = await options.getThreads();
      writeJson(res, 200, { ok: true, data });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      writeJson(res, 400, { ok: false, error: message });
    }
  }
  async function handleNote(req, res) {
    if (req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (!options?.onNote) {
      writeJson(res, 400, { ok: false, error: "review notes are unavailable for this session" });
      return;
    }
    const raw = await readJson(req);
    const bodyObj = raw && isObjectOrNull(raw) && !Array.isArray(raw) ? (
      /* SAFETY: asserted as VdiffRequestContract. */
      raw
    ) : {};
    const actionRaw = isRuntimeString(bodyObj.action) ? bodyObj.action.trim() : "note";
    const action = actionRaw === "resolve" || actionRaw === "abandon" || actionRaw === "note" ? actionRaw : null;
    if (!action) {
      writeJson(res, 400, { ok: false, error: "note action must be note, resolve, or abandon" });
      return;
    }
    const text = isRuntimeString(bodyObj.body) ? bodyObj.body.trim() : "";
    if (action === "note" && !text) {
      writeJson(res, 400, { ok: false, error: "note body is required" });
      return;
    }
    const file = isRuntimeString(bodyObj.file) ? bodyObj.file : void 0;
    const hunkId = isRuntimeString(bodyObj.hunkId) ? bodyObj.hunkId : void 0;
    const actor = isRuntimeString(bodyObj.actor) ? bodyObj.actor : void 0;
    const taskId = isRuntimeString(bodyObj.taskId) ? bodyObj.taskId : void 0;
    let line;
    if (isRuntimeNumber(bodyObj.line) && Number.isInteger(bodyObj.line)) {
      line = bodyObj.line;
    } else if (isRuntimeString(bodyObj.line) && bodyObj.line.trim()) {
      const parsed = Number(bodyObj.line.trim());
      if (Number.isInteger(parsed)) {
        line = parsed;
      }
    }
    if ((action === "resolve" || action === "abandon") && !taskId?.trim()) {
      writeJson(res, 400, { ok: false, error: "taskId is required for resolve/abandon" });
      return;
    }
    try {
      const noteInput = { action };
      if (text) {
        noteInput.body = text;
      }
      if (file) {
        noteInput.file = file;
      }
      if (line !== void 0) {
        noteInput.line = line;
      }
      if (hunkId) {
        noteInput.hunkId = hunkId;
      }
      if (actor) {
        noteInput.actor = actor;
      }
      if (taskId) {
        noteInput.taskId = taskId;
      }
      const data = await options.onNote(noteInput);
      writeJson(res, 200, { ok: true, data });
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      writeJson(res, 400, { ok: false, error: message });
    }
  }
  async function handleNavigate(req, res) {
    if (req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    const raw = await readJson(req);
    const bodyObj = raw && isObjectOrNull(raw) && !Array.isArray(raw) ? (
      /* SAFETY: asserted as VdiffRequestContract. */
      raw
    ) : {};
    if (bodyObj.ack === true) {
      const commandId = isRuntimeString(bodyObj.id) ? bodyObj.id : "";
      if (!commandId) {
        writeJson(res, 400, { ok: false, error: "navigate ack requires id" });
        return;
      }
      const status = bodyObj.status === "failed" ? "failed" : "applied";
      const error = isRuntimeString(bodyObj.error) ? bodyObj.error : void 0;
      if (pendingNavigate?.id === commandId) {
        pendingNavigate = null;
      }
      const ackInput = { commandId, status };
      if (error) {
        ackInput.error = error;
      }
      options?.onNavigateAck?.(ackInput);
      writeJson(res, 200, { ok: true, data: { id: commandId, status } });
      return;
    }
    const id = isRuntimeString(bodyObj.id) ? bodyObj.id : "";
    const targetRaw = bodyObj.target && isObjectOrNull(bodyObj.target) && !Array.isArray(bodyObj.target) ? (
      /* SAFETY: asserted as VdiffRequestContract. */
      bodyObj.target
    ) : null;
    const file = isRuntimeString(targetRaw?.file) ? targetRaw.file.trim() : "";
    if (!id || !file) {
      writeJson(res, 400, { ok: false, error: "navigate requires id and target.file" });
      return;
    }
    let line;
    if (isRuntimeNumber(targetRaw?.line) && Number.isInteger(targetRaw.line)) {
      line = targetRaw.line;
    }
    const hunkId = isRuntimeString(targetRaw?.hunkId) ? targetRaw.hunkId : void 0;
    const target = { file };
    if (line !== void 0) {
      target.line = line;
    }
    if (hunkId) {
      target.hunkId = hunkId;
    }
    pendingNavigate = {
      id,
      type: "navigate",
      status: isRuntimeString(bodyObj.status) ? bodyObj.status : "pending",
      ts: isRuntimeString(bodyObj.ts) ? bodyObj.ts : void 0,
      target
    };
    liveRevision += 1;
    writeJson(res, 200, { ok: true, data: pendingNavigate });
  }
  async function handleData(res) {
    if (perf) {
      perf.startSpan("server:/data");
    }
    try {
      writeJson(res, 200, {
        ok: true,
        data: await getRecords(),
        liveRevision,
        watching: Boolean(fsWatch)
      });
    } finally {
      if (perf) {
        perf.endSpan("server:/data");
      }
    }
  }
  async function handleFile(requestUrl, res) {
    if (!options?.getFile) {
      writeJson(res, 400, { ok: false, error: "vdiff per-file content is unavailable for this input" });
      return;
    }
    const path7 = requestUrl.searchParams.get("path") ?? "";
    const cl = requestUrl.searchParams.get("cl") ?? "default";
    if (perf) {
      perf.startSpan("server:/file");
    }
    try {
      writeJson(res, 200, { ok: true, data: await options.getFile(path7, cl) });
    } finally {
      if (perf) {
        perf.endSpan("server:/file");
      }
    }
  }
  async function handleBlame(req, requestUrl, res) {
    if (req.method !== "GET") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (!options?.getBlame) {
      writeJson(res, 400, { ok: false, error: "vdiff blame is unavailable for this input" });
      return;
    }
    const path7 = requestUrl.searchParams.get("path") ?? "";
    const cl = requestUrl.searchParams.get("cl") ?? "default";
    const rawSide = requestUrl.searchParams.get("side") ?? "target";
    const side = normalizeBlameSide(rawSide);
    if (!side) {
      writeJson(res, 400, { ok: false, error: `unsupported blame side: ${rawSide}` });
      return;
    }
    if (perf) {
      perf.startSpan("server:/blame");
    }
    try {
      writeJson(res, 200, { ok: true, data: await options.getBlame(path7, cl, side) });
    } finally {
      if (perf) {
        perf.endSpan("server:/blame");
      }
    }
  }
  async function handleSources(res) {
    if (!options?.getSources) {
      writeJson(res, 400, { ok: false, error: "vdiff sources are unavailable for this input" });
      return;
    }
    writeJson(res, 200, { ok: true, data: await options.getSources() });
  }
  async function handleSource(requestUrl, res) {
    if (!options?.getSource || !options?.getSources) {
      writeJson(res, 400, { ok: false, error: "vdiff sources are unavailable for this input" });
      return;
    }
    const id = requestUrl.searchParams.get("id") ?? "";
    const known = await options.getSources();
    if (!known.some((source) => source.id === id)) {
      writeJson(res, 200, { ok: false, error: `unknown source id: ${id}` });
      return;
    }
    if (perf) {
      perf.startSpan("server:/source");
    }
    try {
      const data = await options.getSource(id);
      if (!data) {
        writeJson(res, 200, { ok: false, error: `no diff available for source: ${id}` });
        return;
      }
      writeJson(res, 200, { ok: true, data });
    } finally {
      if (perf) {
        perf.endSpan("server:/source");
      }
    }
  }
  async function handleLayout(req, res) {
    if (req.method !== "GET" && req.method !== "POST") {
      writeText(res, 405, "method not allowed");
      return;
    }
    if (!options?.layoutDir) {
      if (req.method === "POST") {
        await readJson(req).catch(() => void 0);
      }
      writeJson(res, 200, { ok: true, data: { ...DEFAULT_LAYOUT } });
      return;
    }
    if (req.method === "POST") {
      const body = await readJson(req);
      const partial = body && isObjectOrNull(body) && !Array.isArray(body) ? (
        /* SAFETY: asserted as JsonObject. */
        body
      ) : {};
      writeJson(res, 200, { ok: true, data: writeVdiffLayout(options.layoutDir, partial) });
      return;
    }
    writeJson(res, 200, { ok: true, data: readVdiffLayout(options.layoutDir) });
  }
  async function handleRoot(res) {
    if (options?.shellFirst) {
      if (perf) {
        perf.startSpan("server:root");
      }
      try {
        writeHtml(res, renderVdiffHtml([], void 0, {
          perfEnabled,
          historyMode: Boolean(options?.historyMode),
          live: true,
          liveDefault: Boolean(options?.liveDefault)
        }));
      } finally {
        if (perf) {
          perf.endSpan("server:root");
        }
      }
      return;
    }
    if (perf) {
      perf.startSpan("server:root");
    }
    try {
      writeHtml(res, renderVdiffHtml(await getRecords(), void 0, {
        perfEnabled,
        historyMode: Boolean(options?.historyMode),
        live: true,
        liveDefault: Boolean(options?.liveDefault)
      }));
    } finally {
      if (perf) {
        perf.endSpan("server:root");
      }
    }
  }
  function isKnownVdiffPath(pathname) {
    if (pathname === "/") {
      return true;
    }
    if (pathname === "/data") {
      return true;
    }
    if (pathname === "/live") {
      return true;
    }
    if (pathname === "/file") {
      return true;
    }
    if (pathname === "/action") {
      return true;
    }
    if (pathname === "/note") {
      return true;
    }
    if (pathname === "/threads") {
      return true;
    }
    if (pathname === "/navigate") {
      return true;
    }
    if (pathname === "/blame") {
      return true;
    }
    if (pathname === "/sources") {
      return true;
    }
    if (pathname === "/source") {
      return true;
    }
    if (pathname === "/layout") {
      return true;
    }
    if (pathname === "/shutdown") {
      return true;
    }
    if (pathname === "/keepalive") {
      return true;
    }
    return perfEnabled && pathname === "/perf";
  }
  async function handleRequest(req, res) {
    const authority = isRuntimeString(req.headers.host) && req.headers.host.length > 0 ? req.headers.host : host;
    const requestUrl = new URL(req.url ?? "/", `http://${authority}`);
    if (requestUrl.pathname === "/healthz") {
      writeJson(res, 200, { ok: true });
      return;
    }
    if (!isKnownVdiffPath(requestUrl.pathname)) {
      writeText(res, 404, "not found");
      return;
    }
    if (requestUrl.searchParams.get("token") !== token) {
      writeText(res, 403, "forbidden");
      return;
    }
    if (requestUrl.pathname === "/shutdown") {
      await handleShutdown(req, res);
      return;
    }
    markActivity();
    if (requestUrl.pathname === "/keepalive") {
      writeNoContent(res);
      return;
    }
    if (requestUrl.pathname === "/perf") {
      await handlePerf(req, res);
      return;
    }
    if (requestUrl.pathname === "/action") {
      await handleActionRoute(req, res);
      return;
    }
    if (requestUrl.pathname === "/threads") {
      await handleThreads(req, res);
      return;
    }
    if (requestUrl.pathname === "/note") {
      await handleNote(req, res);
      return;
    }
    if (requestUrl.pathname === "/navigate") {
      await handleNavigate(req, res);
      return;
    }
    if (requestUrl.pathname === "/live") {
      const threadRev = isRuntimeFunction(options?.getThreadRevision) ? options.getThreadRevision() : 0;
      writeJson(res, 200, {
        ok: true,
        liveRevision,
        threadRev,
        watching: Boolean(fsWatch),
        pendingNavigate: resolvePendingNavigate()
      });
      return;
    }
    if (requestUrl.pathname === "/data") {
      await handleData(res);
      return;
    }
    if (requestUrl.pathname === "/file") {
      await handleFile(requestUrl, res);
      return;
    }
    if (requestUrl.pathname === "/blame") {
      await handleBlame(req, requestUrl, res);
      return;
    }
    if (requestUrl.pathname === "/sources") {
      await handleSources(res);
      return;
    }
    if (requestUrl.pathname === "/source") {
      await handleSource(requestUrl, res);
      return;
    }
    if (requestUrl.pathname === "/layout") {
      await handleLayout(req, res);
      return;
    }
    await handleRoot(res);
  }
  const server = http.createServer(async (req, res) => {
    try {
      await handleRequest(req, res);
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      writeJson(res, 500, { ok: false, error: message });
    }
  });
  const port = await listen(server, host);
  stopWatchdog = () => {
    if (watchdog) {
      clearInterval(watchdog);
      watchdog = void 0;
    }
  };
  if (options?.onIdleClose) {
    const grace = options.idleGraceMs ?? DEFAULT_IDLE_GRACE_MS;
    const check = options.idleCheckMs ?? DEFAULT_IDLE_CHECK_MS;
    watchdog = setInterval(() => {
      if (!armed || Date.now() - lastSeen < grace) {
        return;
      }
      stopWatchdog();
      void close(server).then(() => options.onIdleClose?.());
    }, check);
    watchdog.unref();
  }
  return {
    url: `http://${host}:${port}/?token=${token}`,
    close: () => {
      stopWatchdog();
      fsWatch?.close();
      fsWatch = void 0;
      return close(server);
    }
  };
}
function listen(server, host) {
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, host, () => {
      server.off("error", reject);
      const address = server.address();
      if (!address || isRuntimeString(address)) {
        reject(new Error("vdiff server did not bind to a TCP port"));
        return;
      }
      resolve(address.port);
    });
  });
}
function close(server, opts) {
  return new Promise((resolve, reject) => {
    server.close((err) => {
      if (err) {
        reject(err);
        return;
      }
      resolve();
    });
    server.closeIdleConnections?.();
    if (opts?.force) {
      server.closeAllConnections?.();
    }
  });
}
function readJson(req) {
  return new Promise((resolve, reject) => {
    let body = "";
    req.setEncoding("utf8");
    req.on("data", (chunk) => {
      body += chunk;
      if (body.length > 64 * 1024) {
        reject(new Error("request body too large"));
      }
    });
    req.on("end", () => {
      try {
        resolve(body ? JSON.parse(body) : {});
      } catch (err) {
        reject(err);
      }
    });
    req.on("error", reject);
  });
}
function writeHtml(res, html) {
  res.writeHead(200, {
    "Content-Type": "text/html; charset=utf-8",
    "Cache-Control": "no-store"
  });
  res.end(html);
}
function writeJson(res, status, body) {
  res.writeHead(status, {
    "Content-Type": "application/json; charset=utf-8",
    "Cache-Control": "no-store"
  });
  res.end(JSON.stringify(body));
}
function writeNoContent(res) {
  res.writeHead(204, { "Cache-Control": "no-store" });
  res.end();
}
function writeText(res, status, body) {
  res.writeHead(status, {
    "Content-Type": "text/plain; charset=utf-8",
    "Cache-Control": "no-store"
  });
  res.end(body);
}
function withClientSource(payload, source) {
  if (payload === void 0) {
    return { source };
  }
  if (payload && isObjectOrNull(payload) && !Array.isArray(payload)) {
    return { ...payload, source };
  }
  return { source, value: payload };
}
function exposePerfEventSource(event) {
  const payload = event.payload;
  if (payload && isObjectOrNull(payload) && !Array.isArray(payload)) {
    const source = (
      /* SAFETY: asserted as JsonObject. */
      payload.source
    );
    if (isRuntimeString(source)) {
      return { ...event, source };
    }
  }
  return { ...event };
}
function normalizeBlameSide(rawSide) {
  const normalized = rawSide.trim().toLowerCase();
  if (normalized === "target") {
    return "target";
  }
  if (normalized === "old" || normalized === "base") {
    return normalized;
  }
  if (normalized === "new" || normalized === "current" || normalized === "worktree") {
    return "new";
  }
  return void 0;
}

// src/vdiff/window.ts
import os from "node:os";
import path2 from "node:path";
async function launchVdiffWindow(url) {
  const persistent = ensureVdiffBrowserProfileDir();
  const result = await launchInProfile(url, persistent, false);
  if (result.ok) {
    return result;
  }
  recreateVdiffBrowserProfile(persistent);
  const recreated = await launchInProfile(url, persistent, false);
  if (recreated.ok) {
    return recreated;
  }
  const temp = fs.mkdtempSync(path2.join(os.tmpdir(), "soda-vdiff-"));
  const tempResult = await launchInProfile(url, temp, true);
  if (!tempResult.ok) {
    cleanupProfile(temp);
    return { ok: false, error: result.error ?? tempResult.error };
  }
  return tempResult;
}
function vdiffBrowserArgs(url, profileDir) {
  return [
    `--user-data-dir=${profileDir}`,
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-sync",
    "--disable-search-engine-choice-screen",
    "--disable-features=msEdgeIdentityFre,msImplicitSignin,ChromeWhatsNewUI,EdgeFirstRunUI",
    `--app=${url}`
  ];
}
function browserTargets() {
  if (process.platform === "darwin") {
    return existingApps([
      ["Microsoft Edge", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"],
      ["Google Chrome", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"],
      ["Chromium", "/Applications/Chromium.app/Contents/MacOS/Chromium"]
    ]);
  }
  if (process.platform === "win32") {
    return [
      ...existingApps([
        ["Microsoft Edge", "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe"],
        ["Microsoft Edge", "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe"],
        ["Google Chrome", "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe"],
        ["Google Chrome", "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe"]
      ]),
      { name: "Microsoft Edge", command: "msedge" },
      { name: "Google Chrome", command: "chrome" }
    ];
  }
  return [
    { name: "Microsoft Edge", command: "microsoft-edge" },
    { name: "Google Chrome", command: "google-chrome" },
    { name: "Chromium", command: "chromium" },
    { name: "Chromium Browser", command: "chromium-browser" }
  ];
}
function existingApps(apps) {
  return apps.filter(([, command]) => fs.existsSync(command)).map(([name, command]) => ({ name, command }));
}
async function launchInProfile(url, profileDir, cleanup) {
  const args = vdiffBrowserArgs(url, profileDir);
  const failures = [];
  for (const target of browserTargets()) {
    const result = await tryLaunch(target.command, args, cleanup ? profileDir : void 0);
    if (result.ok) {
      return { ...result, launcher: target.name };
    }
    failures.push(`${target.name}: ${result.error}`);
  }
  return {
    ok: false,
    error: failures.length > 0 ? failures.join("; ") : "no app-window launcher is configured for this platform"
  };
}
function tryLaunch(command, args, cleanupDir) {
  const r = launchBrowserWindow(command, args);
  if (!r.ok) {
    cleanupProfile(cleanupDir);
    return Promise.resolve({ ok: false, error: r.error });
  }
  if (cleanupDir) {
  }
  return Promise.resolve({ ok: true, pid: r.pid });
}
function cleanupProfile(profileDir) {
  if (!profileDir) {
    return;
  }
  fs.rmSync(profileDir, { recursive: true, force: true });
}

// src/vdiff/session.ts
import path3 from "node:path";
function formatVdiffWorkerReadiness(payload) {
  return `${JSON.stringify(payload)}
`;
}
function parseVdiffWorkerReadiness(line) {
  const trimmed = line.trim();
  if (!trimmed) {
    return null;
  }
  try {
    const parsed = (
      /* SAFETY: asserted as Partial<VdiffWorkerReadiness>. */
      JSON.parse(trimmed)
    );
    return {
      ok: Boolean(parsed.ok),
      sessionId: parsed.sessionId ?? "",
      workerPid: parsed.workerPid ?? -1,
      url: parsed.url ?? "",
      mode: parsed.mode ?? "",
      window: parsed.window ?? "",
      logPath: parsed.logPath ?? "",
      sessionPath: parsed.sessionPath ?? "",
      startedAt: parsed.startedAt ?? "",
      readyAt: parsed.readyAt ?? "",
      launcher: parsed.launcher,
      browserPid: parsed.browserPid,
      error: parsed.error,
      hint: parsed.hint,
      status: parsed.status,
      cwd: isRuntimeString(parsed.cwd) ? parsed.cwd : void 0,
      repoRoot: isRuntimeString(parsed.repoRoot) ? parsed.repoRoot : void 0,
      idleCloseReason: isRuntimeString(parsed.idleCloseReason) ? parsed.idleCloseReason : void 0
    };
  } catch {
    return null;
  }
}
function writeVdiffWorkerReadiness(payload) {
  const baseDir = payload.cwd ?? (payload.sessionPath || payload.logPath ? path3.dirname(payload.sessionPath || payload.logPath) : process.cwd());
  const sessionPath = payload.sessionPath || path3.join(baseDir, `.sd-vdiff-${suffixForSession(payload.sessionId)}.json`);
  const logPath = payload.logPath || path3.join(baseDir, `.sd-vdiff-${suffixForSession(payload.sessionId)}.log`);
  const cwd = payload.cwd ?? path3.dirname(sessionPath);
  const repoRoot = payload.repoRoot ?? cwd;
  const normalized = {
    ...payload,
    sessionId: payload.sessionId,
    workerPid: payload.workerPid ?? process.pid,
    cwd,
    repoRoot,
    sessionPath,
    logPath,
    status: payload.status ?? (payload.ok ? "ready" : "failed")
  };
  pruneVdiffDiagnostics(path3.dirname(sessionPath));
  writeAtomicFile(sessionPath, `${JSON.stringify(sessionRecord(normalized))}
`);
  appendAtomicFile(logPath, `${JSON.stringify(logRecord(normalized))}
`);
}
function sendVdiffWorkerReadiness(readyChannel, payload) {
  if (isRuntimeFunction(readyChannel.write)) {
    readyChannel.write(formatVdiffWorkerReadiness(payload));
  }
  if (isRuntimeFunction(readyChannel.close)) {
    readyChannel.close();
  }
}
function sessionRecord(payload) {
  return {
    pid: payload.workerPid,
    cwd: payload.cwd ?? path3.dirname(payload.sessionPath),
    repoRoot: payload.repoRoot ?? payload.cwd ?? path3.dirname(payload.sessionPath),
    url: payload.url,
    status: payload.status,
    startedAt: payload.startedAt,
    readyAt: payload.readyAt,
    launcher: payload.launcher,
    error: payload.error,
    idleCloseReason: payload.idleCloseReason,
    sessionId: payload.sessionId,
    workerPid: payload.workerPid
  };
}
function logRecord(payload) {
  return {
    sessionId: payload.sessionId,
    workerPid: payload.workerPid,
    url: payload.url,
    status: payload.status,
    launcher: payload.launcher,
    error: payload.error,
    idleCloseReason: payload.idleCloseReason,
    startedAt: payload.startedAt,
    readyAt: payload.readyAt
  };
}
function suffixForSession(sessionId) {
  return sessionId.replace(/[^a-z0-9._-]+/gi, "-").toLowerCase();
}
function pruneVdiffDiagnostics(dir) {
  if (!fs.existsSync(dir)) {
    return;
  }
  const staleBefore = Date.now() - 31 * 24 * 60 * 60 * 1e3;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (!entry.isFile()) {
      continue;
    }
    if (!/^\.sd-vdiff-.*\.(json|log)$/.test(entry.name)) {
      continue;
    }
    const fullPath = path3.join(dir, entry.name);
    try {
      if (fs.statSync(fullPath).mtimeMs < staleBefore) {
        fs.rmSync(fullPath, { force: true });
      }
    } catch {
    }
  }
}
function writeAtomicFile(filePath, content) {
  fs.mkdirSync(path3.dirname(filePath), { recursive: true });
  const tempPath = path3.join(path3.dirname(filePath), `.${path3.basename(filePath)}.${process.pid}.${Date.now()}.${Math.random().toString(16).slice(2)}.tmp`);
  try {
    fs.writeFileSync(tempPath, content, "utf8");
    fs.rmSync(filePath, { force: true });
    fs.renameSync(tempPath, filePath);
  } catch (err) {
    try {
      fs.rmSync(tempPath, { force: true });
    } catch {
    }
    throw err;
  }
}
function appendAtomicFile(filePath, content) {
  const existing = fs.existsSync(filePath) ? fs.readFileSync(filePath, "utf8") : "";
  writeAtomicFile(filePath, `${existing}${content}`);
}

// src/review/capturedInput.ts
function readDiffFile(diffPath) {
  let text;
  try {
    text = fs.readFileSync(diffPath, "utf8");
  } catch (err) {
    throw new SodaError({
      sdMessage: `soda: cannot read sd diff JSON ${diffPath}: ${/* SAFETY: asserted as Error. */
      err.message}`
    });
  }
  return readDiffJson(text, diffPath);
}
function readDiffJson(text, source) {
  let parsed;
  try {
    parsed = JSON.parse(text);
  } catch (err) {
    throw new SodaError({
      sdMessage: `soda: cannot parse sd diff JSON from ${source}: ${/* SAFETY: asserted as Error. */
      err.message}`
    });
  }
  if (!isDiffEnvelope(parsed)) {
    throw new SodaError({
      sdMessage: `soda: ${source} is not sd diff JSON output.`,
      hint: "Capture one with: sd diff > diff.json"
    });
  }
  return parsed.data;
}
function readStdin(stream = process.stdin) {
  return new Promise((resolve, reject) => {
    let text = "";
    stream.setEncoding("utf8");
    stream.on("data", (chunk) => {
      text += chunk;
    });
    stream.on("error", reject);
    stream.on("end", () => {
      resolve(text);
    });
  });
}
function isDiffEnvelope(value) {
  if (!isObjectOrNull(value) || value === null) {
    return false;
  }
  const envelope = (
    /* SAFETY: asserted as { ok?: unknown; command?: unknown; data?: unknown }. */
    value
  );
  return envelope.ok === true && envelope.command === "diff" && Array.isArray(envelope.data) && envelope.data.every((record) => isObjectOrNull(record) && record !== null);
}

// src/review/source.ts
var REVIEW_HISTORY_TOKEN = "...";
var REVIEW_HISTORY_DEFAULT_MAX = 25;
function resolveReviewSource(ctx, target, options) {
  if (target === void 0) {
    if (options.stream) {
      const streamId = options.stream === "." ? currentStream(readStreams(ctx.workspaceDir, { wtName: ctx.wtName }), ctx.wtName) : options.stream;
      return { kind: "stream", id: streamId, stream: options.stream };
    }
    if (options.c) {
      const pending2 = readPending(ctx.workspaceDir, ctx.wtName);
      return pending2.changelists[options.c] ? { kind: "changelist", id: options.c, c: options.c } : { kind: "commit", id: options.c, c: options.c };
    }
    return void 0;
  }
  const streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (target === ".") {
    const activeStream = currentStream(streams, ctx.wtName);
    return { kind: "stream", id: activeStream, stream: target };
  }
  if (Object.prototype.hasOwnProperty.call(streams.streams, target)) {
    return { kind: "stream", id: target, stream: target };
  }
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  if (pending.changelists[target]) {
    return { kind: "changelist", id: target, c: target };
  }
  return { kind: "commit", id: target, c: target };
}
function assertReviewSourceSelector(commandName, target, options) {
  const explicitSelectors = [options.stream, options.c, options.stdin, options.fromDiff].filter((value) => value !== void 0 && value !== false);
  if (explicitSelectors.length > 1) {
    throw new SodaError({
      sdMessage: `soda: ${commandName} source selector conflict: explicit source selectors cannot be combined.`,
      hint: "Choose one of -s, -c, -i, or -p."
    });
  }
  if (target !== void 0 && explicitSelectors.length > 0) {
    throw new SodaError({
      sdMessage: `soda: ${commandName} source selector conflict: positional target cannot be combined with -s, -c, -i, or -p.`,
      hint: "Choose either a positional target or an explicit source selector, but not both."
    });
  }
}
function resolveReviewHistoryDepth(options) {
  const parsed = options.m === void 0 ? REVIEW_HISTORY_DEFAULT_MAX : Number.parseInt(options.m, 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : REVIEW_HISTORY_DEFAULT_MAX;
}
function assertHistoryDepthAliasOnly(commandName, historyAlias, options) {
  if (!historyAlias && options.m !== void 0) {
    throw new SodaError({
      sdMessage: `soda: sd ${commandName} -m applies to the commit-history view opened by \`sd ${commandName} ...\`.`,
      hint: `Combine -m with the ... alias, for example \`sd ${commandName} ... -m 50\`.`
    });
  }
}
function isReviewHistoryAlias(target) {
  return target === REVIEW_HISTORY_TOKEN;
}

// src/vdiff/blame.ts
function defaultRunner(call) {
  return pal.blame.porcelain(call);
}
function selectBlameContent(record, side) {
  const normalizedSide = side.trim().toLowerCase();
  if (normalizedSide === "target") {
    return isRuntimeString(record.newContent) ? record.newContent : void 0;
  }
  if (normalizedSide === "old" || normalizedSide === "base") {
    return isRuntimeString(record.oldContent) ? record.oldContent : void 0;
  }
  if (normalizedSide === "new" || normalizedSide === "current" || normalizedSide === "worktree") {
    return isRuntimeString(record.newContent) ? record.newContent : void 0;
  }
  return void 0;
}
function blameRenderedContent(content, opts) {
  const runner = opts.runner ?? defaultRunner;
  const result = runner({
    cwd: opts.cwd,
    content,
    repoRelPath: opts.repoRelPath,
    env: opts.env
  });
  if (result.status !== 0) {
    const detail = result.stderr || result.stdout || "unknown git blame error";
    throw new Error(`git blame failed: ${detail}`);
  }
  return parsePorcelainBlame(result.stdout);
}

// src/vdiff/mergeRecords.ts
import path4 from "node:path";
function buildMergeRecords(ctx) {
  const { conflicts } = readConflicts(ctx.workspaceDir, ctx.wtName);
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const records = [];
  for (const c of conflicts) {
    const owners = conflictOwners(pending, c);
    const { chunks } = chunksOf(ctx.repoRoot, c);
    const conflictChunks = chunks.filter((r) => r.kind === "conflict");
    const currentRef = c.currentRef?.ref ?? null;
    const otherRef = c.otherRef?.ref ?? null;
    const currentName = c.currentRef?.name ?? null;
    const otherName = c.otherRef?.name ?? null;
    records.push({
      kind: "merge",
      path: c.path,
      cl: owners,
      currentRef,
      currentName,
      otherRef,
      otherName,
      base: b64ToText(c.base),
      current: b64ToText(c.ours),
      other: b64ToText(c.theirs),
      // The current worktree projection of the decisions so far. applyResolution
      // re-renders the worktree on every (partial) resolve, so surfacing it here is
      // a true "result" pane without the UX recomputing the projection itself. null
      // means the file is currently deleted by the decisions made so far.
      result: worktreeText(ctx.repoRoot, c.path),
      total: conflictChunks.length,
      unresolved: conflictChunks.filter((r) => c.decisions?.[r.id] === void 0).length
    });
    let ordinal = 0;
    for (const chunk of conflictChunks) {
      const decision = c.decisions?.[chunk.id];
      records.push({
        kind: "mergeChunk",
        path: c.path,
        chunk: chunk.id,
        ordinal,
        currentRef,
        currentName,
        otherRef,
        otherName,
        base: sideText(chunk.base),
        current: sideText(chunk.ours),
        other: sideText(chunk.theirs),
        status: decision ? "resolved" : "unresolved",
        accepted: decision ? acceptedIdentity(c, decision.ref) : null
      });
      ordinal++;
    }
  }
  return records;
}
function b64ToText(b64) {
  return b64 === null ? null : Buffer.from(b64, "base64").toString("utf8");
}
function sideText(side) {
  return side.present ? joinLines(side.lines).toString("utf8") : null;
}
function worktreeText(repoRoot, repoRel) {
  const abs = path4.join(repoRoot, repoRel);
  return fs.existsSync(abs) ? fs.readFileSync(abs, "utf8") : null;
}
function acceptedIdentity(c, positional) {
  if (positional === "ours") {
    return c.currentRef?.ref ?? "ours";
  }
  if (positional === "theirs") {
    return c.otherRef?.ref ?? "theirs";
  }
  return "base";
}

// src/vdiff/bundle.ts
function vdiffMetaFields(ctx) {
  const head = readHeadDirect(ctx.repoRoot);
  const branch = head.ref ? head.ref.replace(/^refs\/heads\//, "") : "(detached)";
  const stream = currentStream(readStreams(ctx.workspaceDir), ctx.wtName);
  return { root: ctx.repoRoot, branch, stream };
}
function enrichVdiffMeta(records, ctx) {
  const fields = vdiffMetaFields(ctx);
  let found = false;
  const out = sortVdiffFileRecords(records).map((record) => {
    if (record.kind === "meta") {
      found = true;
      return { ...record, ...fields };
    }
    return record;
  });
  if (!found) {
    out.unshift({ kind: "meta", head: "", ...fields });
  }
  return out;
}
function sortVdiffFileRecords(records) {
  return [...records].sort((a, b) => {
    const aKind = String(a.kind ?? "");
    const bKind = String(b.kind ?? "");
    if (aKind === "meta" || bKind === "meta") {
      return aKind === bKind ? 0 : aKind === "meta" ? -1 : 1;
    }
    if (aKind === "file" && bKind === "file") {
      return compareVdiffFileRecords(a, b);
    }
    if (aKind === "file" || bKind === "file") {
      return aKind === "file" ? -1 : 1;
    }
    return 0;
  });
}
function compareVdiffFileRecords(a, b) {
  const pathCompare = String(a.path ?? "").replace(/\\/g, "/").localeCompare(String(b.path ?? "").replace(/\\/g, "/"));
  if (pathCompare !== 0) {
    return pathCompare;
  }
  return String(a.cl ?? "default").localeCompare(String(b.cl ?? "default"));
}
function manifestFileRecords(pending) {
  const records = [];
  for (const [cl, ch] of orderedChangelists(pending.changelists)) {
    for (const f of ch.files) {
      records.push({ kind: "file", path: depotToRepoRel(f.depotPath), action: f.action, cl, type: f.type });
    }
  }
  return sortVdiffFileRecords(records);
}

// src/vdiff/providerOperations.ts
function createVdiffProviderOperations() {
  return {
    buildDiffResultSet,
    buildStreamPreviewFileRecords,
    buildStreamPreviewManifestRecords,
    listSubmittedHistory,
    readHeadDirect,
    blameRenderedContent,
    selectBlameContent,
    buildMergeRecords,
    enrichVdiffMeta,
    manifestFileRecords,
    expandVdiffRecords,
    readPending,
    repoRelative,
    startPerfMilestone,
    applyVdiffSourceMeta,
    resultSetToRecords
  };
}
function startPerfMilestone(perf, name, payload) {
  if (!perf) {
    return void 0;
  }
  perf.recordEvent(name, payload);
  perf.startSpan(name, payload);
  return () => perf.endSpan(name, payload);
}
function applyVdiffSourceMeta(records, source) {
  if (!source) {
    return records;
  }
  const next = [...records];
  const meta = {
    sourceKind: source.kind,
    sourceId: source.id
  };
  if (source.kind === "stream") {
    meta.previewKind = "stream";
    meta.previewStream = source.id;
  }
  if (source.kind === "commit") {
    meta.previewKind = "commit";
    meta.previewCommit = source.id;
  }
  const metaIndex = next.findIndex((record) => record.kind === "meta");
  if (metaIndex >= 0) {
    next[metaIndex] = { ...next[metaIndex], ...meta };
  } else {
    next.unshift({ kind: "meta", ...meta });
  }
  return next;
}
function resultSetToRecords(rs) {
  return sortVdiffFileRecords(rs.records.map((record) => {
    const out = {};
    for (const field of record.fields) {
      addField(out, field);
    }
    return out;
  }));
}
function addField(out, field) {
  const existing = out[field.tag];
  if (existing === void 0) {
    out[field.tag] = field.value;
  } else if (Array.isArray(existing)) {
    existing.push(field.value);
  } else {
    out[field.tag] = [existing, field.value];
  }
}

// src/review/providers.ts
import path5 from "node:path";
function createVdiffProviders(options) {
  const ctx = options.ctx;
  const activeDiffOptions = options.activeDiffOptions;
  const resolvedSource = options.resolvedSource;
  const committedPreviewMode = options.committedPreviewMode;
  const ellipsisAlias = options.ellipsisAlias;
  const historyDepth = options.historyDepth;
  const perf = options.perf;
  const operations = options.operations;
  const getBundle = async () => {
    const finishGetBundle = operations.startPerfMilestone(perf, "vdiff:get-bundle");
    try {
      const finishDiffResultSet = operations.startPerfMilestone(perf, "vdiff:diff-result-set");
      let diffRecords;
      try {
        diffRecords = operations.resultSetToRecords(await operations.buildDiffResultSet(
          ctx,
          [],
          activeDiffOptions,
          true,
          { fullText: true, inProcessFullContext: true, perf }
        ));
      } finally {
        finishDiffResultSet?.();
      }
      const finishMergeRecords = operations.startPerfMilestone(perf, "vdiff:merge-records");
      let mergeRecords;
      try {
        mergeRecords = operations.buildMergeRecords(ctx);
      } finally {
        finishMergeRecords?.();
      }
      const finishEnrichMeta = operations.startPerfMilestone(perf, "vdiff:enrich-meta");
      try {
        return operations.applyVdiffSourceMeta(operations.enrichVdiffMeta([...diffRecords, ...mergeRecords], ctx), resolvedSource);
      } finally {
        finishEnrichMeta?.();
      }
    } finally {
      finishGetBundle?.();
    }
  };
  const getManifest = async () => {
    if (committedPreviewMode) {
      return getBundle();
    }
    if (activeDiffOptions.stream) {
      return operations.applyVdiffSourceMeta(operations.enrichVdiffMeta(await operations.buildStreamPreviewManifestRecords(ctx, activeDiffOptions.stream, perf), ctx), resolvedSource);
    }
    const pending = operations.readPending(ctx.workspaceDir, ctx.wtName);
    const head = operations.readHeadDirect(ctx.repoRoot).sha ?? "";
    return operations.applyVdiffSourceMeta(operations.enrichVdiffMeta([
      { kind: "meta", head },
      ...operations.manifestFileRecords(pending),
      ...operations.buildMergeRecords(ctx)
    ], ctx), resolvedSource);
  };
  const getFile = committedPreviewMode ? void 0 : async (filePath, cl) => {
    const requestedPath = path5.isAbsolute(filePath) ? operations.repoRelative(filePath, ctx) : filePath;
    if (activeDiffOptions.stream) {
      return [await operations.buildStreamPreviewFileRecords(ctx, activeDiffOptions.stream, requestedPath, perf)];
    }
    const records = operations.resultSetToRecords(await operations.buildDiffResultSet(
      ctx,
      [requestedPath],
      { c: cl, stream: activeDiffOptions.stream },
      true,
      { fullText: true, inProcessFullContext: true }
    ));
    return operations.expandVdiffRecords(records).filter((record) => record.kind === "file" && String(record.path ?? "") === requestedPath);
  };
  const getBlame = committedPreviewMode ? void 0 : async (filePath, cl, side) => {
    const files = await getFile?.(filePath, cl);
    const record = files?.find((entry) => entry.kind === "file" && String(entry.path ?? "") === filePath);
    if (!record || record.kind !== "file") {
      throw new Error(`vdiff blame is unavailable for ${filePath} in ${cl}`);
    }
    const content = operations.selectBlameContent(record, side);
    if (!isRuntimeString(content)) {
      throw new Error(`vdiff blame is unsupported for ${side} side of ${filePath}`);
    }
    const repoRelPath = path5.isAbsolute(filePath) ? operations.repoRelative(filePath, ctx) : operations.repoRelative(path5.join(ctx.repoRoot, filePath), ctx);
    return operations.blameRenderedContent(content, { cwd: ctx.repoRoot, repoRelPath });
  };
  const getSources = ellipsisAlias ? () => operations.listSubmittedHistory(ctx.repoRoot, historyDepth).map((entry) => ({
    id: entry.cl,
    label: entry.description,
    date: entry.date,
    user: entry.user
  })) : void 0;
  const getSource = ellipsisAlias ? async (id) => operations.applyVdiffSourceMeta(
    operations.enrichVdiffMeta(operations.resultSetToRecords(await operations.buildDiffResultSet(
      ctx,
      [],
      { c: id },
      true,
      { fullText: true, inProcessFullContext: true, perf }
    )), ctx),
    { kind: "commit", id, c: id }
  ) : void 0;
  return { getBundle, getManifest, getFile, getBlame, getSources, getSource };
}

// src/review/controller.ts
var ReviewController = class {
  constructor(providers, actionHandler) {
    this.providers = providers;
    this.actionHandler = actionHandler;
  }
  providers;
  actionHandler;
  generation = 0;
  records = [];
  sources = [];
  selectedFileIndex = 0;
  selectedFileId = null;
  loading = false;
  error;
  detailRequest = 0;
  subscribers = /* @__PURE__ */ new Set();
  snapshot() {
    const snap = {
      generation: this.generation,
      records: this.records,
      sources: this.sources,
      selectedFileIndex: this.selectedFileIndex,
      selectedFileId: this.selectedFileId,
      loading: this.loading
    };
    if (this.error) {
      snap.error = this.error;
    }
    return snap;
  }
  subscribe(subscriber) {
    this.subscribers.add(subscriber);
    subscriber(this.snapshot());
    return () => {
      this.subscribers.delete(subscriber);
    };
  }
  async refresh() {
    const generation = ++this.generation;
    this.loading = true;
    this.error = void 0;
    this.emit();
    try {
      const records = normalizeVdiffRecords(await this.providers.getManifest());
      if (generation !== this.generation) {
        return;
      }
      this.records = records;
      this.reconcileSelection();
      this.emit();
      this.prefetchSelectedFileInBackground();
    } catch (err) {
      if (generation === this.generation) {
        this.error = err instanceof Error ? err.message : String(err);
      }
    } finally {
      if (generation === this.generation) {
        this.loading = false;
        this.emit();
      }
    }
  }
  async loadSources() {
    if (!this.providers.getSources) {
      this.sources = [];
      this.emit();
      return;
    }
    this.sources = await this.providers.getSources();
    this.emit();
  }
  async selectSource(id) {
    if (!this.providers.getSource) {
      throw new Error("review source selection is unavailable");
    }
    const generation = ++this.generation;
    this.loading = true;
    this.emit();
    try {
      const records = await this.providers.getSource(id);
      if (generation === this.generation) {
        this.records = normalizeVdiffRecords(records);
        this.setSelectionByIndex(0);
        await this.prefetchSelectedFile(generation);
      }
    } finally {
      if (generation === this.generation) {
        this.loading = false;
        this.emit();
      }
    }
  }
  async dispatch(action) {
    if (!this.actionHandler) {
      throw new Error("review mutations are unavailable");
    }
    const generation = ++this.generation;
    const records = await this.actionHandler(action);
    if (generation === this.generation) {
      this.records = normalizeVdiffRecords(records);
      this.reconcileSelection();
      this.emit();
      this.prefetchSelectedFileInBackground();
    }
  }
  async selectNextFile(delta) {
    const records = this.selectableRecords();
    if (records.length === 0) {
      this.setSelectionByIndex(0);
      return;
    }
    this.setSelectionByIndex(this.selectedFileIndex + delta);
    this.emit();
    this.prefetchSelectedFileInBackground();
  }
  async selectFileIndex(fileIndex) {
    const selectedFile = getReviewFiles(
      /* SAFETY: asserted as VdiffRecord[]. */
      this.records
    )[fileIndex];
    if (!selectedFile) {
      return;
    }
    const selectableIndex = this.selectableRecords().findIndex(
      (record) => createReviewSelectableIdentifier(
        /* SAFETY: asserted as VdiffRecord. */
        record
      ) === createReviewSelectableIdentifier(selectedFile)
    );
    if (selectableIndex < 0) {
      return;
    }
    this.setSelectionByIndex(selectableIndex);
    this.emit();
    this.prefetchSelectedFileInBackground();
  }
  async selectFileId(fileId) {
    const selectableIndex = this.selectableRecords().findIndex(
      (record) => createReviewSelectableIdentifier(
        /* SAFETY: asserted as VdiffRecord. */
        record
      ) === fileId
    );
    if (selectableIndex < 0) {
      return;
    }
    this.setSelectionByIndex(selectableIndex);
    this.emit();
    this.prefetchSelectedFileInBackground();
  }
  selectedFile() {
    const selected = this.selectedRecord();
    return selected?.kind === "file" ? selected : void 0;
  }
  selectedRecord() {
    return this.selectableRecords()[this.selectedFileIndex];
  }
  async prefetchSelectedFile(generation, selected = this.selectedFile()) {
    if (!selected || !this.providers.getFile || !isRuntimeString(selected.path)) {
      return;
    }
    const records = await this.providers.getFile(selected.path, String(selected.cl ?? "default"));
    if (generation !== this.generation) {
      return;
    }
    const fullFile = normalizeVdiffRecords(records).find((record) => record.kind === "file");
    if (!fullFile) {
      return;
    }
    this.records = this.records.map(
      (record) => record.kind === "file" && record.path === selected.path ? fullFile : record
    );
  }
  prefetchSelectedFileInBackground() {
    const generation = this.generation;
    const selected = this.selectedFile();
    if (!selected || !this.providers.getFile || !isRuntimeString(selected.path)) {
      return;
    }
    const request = ++this.detailRequest;
    queueMicrotask(() => {
      void this.prefetchSelectedFile(generation, selected).then(() => {
        if (generation === this.generation && request === this.detailRequest) {
          this.error = void 0;
          this.emit();
        }
      }, (err) => {
        if (generation === this.generation && request === this.detailRequest) {
          this.error = err instanceof Error ? err.message : String(err);
          this.emit();
        }
      });
    });
  }
  selectableRecords() {
    const files = (
      /* SAFETY: asserted as NormalizedVdiffRecord[]. */
      getReviewFiles(
        /* SAFETY: asserted as VdiffRecord[]. */
        this.records
      )
    );
    const merges = this.records.filter(
      (record) => record.kind === "merge" || record.kind === "mergeChunk"
    );
    return [...files, ...merges];
  }
  setSelectionByIndex(index) {
    const selectable = this.selectableRecords();
    if (selectable.length === 0) {
      this.selectedFileIndex = 0;
      this.selectedFileId = null;
      return;
    }
    this.selectedFileIndex = Math.max(0, Math.min(selectable.length - 1, index));
    this.selectedFileId = createReviewSelectableIdentifier(
      /* SAFETY: asserted as VdiffRecord. */
      selectable[this.selectedFileIndex]
    );
  }
  reconcileSelection() {
    const selectable = this.selectableRecords();
    if (selectable.length === 0) {
      this.selectedFileIndex = 0;
      this.selectedFileId = null;
      return;
    }
    if (this.selectedFileId) {
      const byId = selectable.findIndex(
        (record) => createReviewSelectableIdentifier(
          /* SAFETY: asserted as VdiffRecord. */
          record
        ) === this.selectedFileId
      );
      if (byId >= 0) {
        this.selectedFileIndex = byId;
        return;
      }
    }
    this.setSelectionByIndex(this.selectedFileIndex);
  }
  emit() {
    const snapshot = this.snapshot();
    for (const subscriber of this.subscribers) {
      subscriber(snapshot);
    }
  }
};

// src/review/sessionLifecycle.ts
function tryBindReviewSession(input) {
  try {
    const repoRoot = resolveRepoRoot(input.cwd, input.repoRootHint);
    if (!repoRoot || !isWorkspaceInitialized(repoRoot)) {
      return null;
    }
    const workspaceDir = repoWorkspaceDir(repoRoot);
    createReviewSession({
      workspaceDir,
      repoRoot,
      sessionId: input.sessionId,
      surface: input.surface,
      cwd: input.cwd,
      now: input.now
    });
    updateReviewSessionRuntime({
      workspaceDir,
      sessionId: input.sessionId,
      runtime: input.runtime,
      now: input.now
    });
    if (input.records) {
      writeReviewSessionStructure(
        workspaceDir,
        input.sessionId,
        buildReviewSessionStructure({
          sessionId: input.sessionId,
          records: input.records,
          generatedAt: (input.now ?? (() => /* @__PURE__ */ new Date()))().toISOString()
        })
      );
    }
    return {
      workspaceDir,
      sessionId: input.sessionId,
      sessionDir: reviewSessionDir(workspaceDir, input.sessionId)
    };
  } catch {
    return null;
  }
}
function tryRefreshReviewSessionStructure(bound, records, now = () => /* @__PURE__ */ new Date()) {
  if (!bound) {
    return;
  }
  try {
    writeReviewSessionStructure(
      bound.workspaceDir,
      bound.sessionId,
      buildReviewSessionStructure({
        sessionId: bound.sessionId,
        records,
        generatedAt: now().toISOString()
      })
    );
  } catch {
  }
}
function tryDisposeBoundReviewSession(bound) {
  if (!bound) {
    return;
  }
  try {
    disposeReviewSession({
      workspaceDir: bound.workspaceDir,
      sessionId: bound.sessionId
    });
  } catch {
  }
}
function resolveRepoRoot(cwd, hint) {
  const candidates = [hint, cwd].filter((value) => Boolean(value && value.trim()));
  for (const candidate of candidates) {
    try {
      return findRepoRoot(candidate);
    } catch {
    }
  }
  return null;
}

// src/commands/vdiff.ts
var INTERNAL_VDIFF_WORKER_ARG = "--__vdiff-worker";
var INTERNAL_VDIFF_HISTORY_ARG = "--__vdiff-history";
var INTERNAL_VDIFF_WORKER_READY_CHANNEL_FD = 3;
var INTERNAL_VDIFF_WORKER_BOOTSTRAP_TIMEOUT_MS = 8e3;
function createWorkerReadyChannel(state) {
  return {
    write(chunk) {
      const lines = chunk.split(/\r?\n/).filter(Boolean);
      for (const line of lines) {
        const parsed = parseVdiffWorkerReadiness(line);
        if (parsed) {
          state.readiness = parsed;
          state.ready = true;
          return false;
        }
      }
      return true;
    },
    close() {
      state.ready = state.ready || Boolean(state.readiness);
    }
  };
}
function createWorkerDiagnosticPaths(sessionId, baseDir = process.cwd()) {
  const suffix = sessionId.replace(/[^a-z0-9._-]+/gi, "-").toLowerCase();
  return {
    logPath: path6.join(baseDir, `.sd-vdiff-${suffix}.log`),
    sessionPath: path6.join(baseDir, `.sd-vdiff-${suffix}.json`)
  };
}
function emitWorkerReadiness(readyChannel, payload) {
  const readyMessage = {
    ok: payload?.ok ?? true,
    sessionId: payload?.sessionId ?? "vdiff-worker",
    workerPid: payload?.workerPid ?? process.pid,
    url: payload?.url ?? "",
    mode: payload?.mode ?? "launch",
    window: payload?.window ?? "hidden",
    logPath: payload?.logPath ?? "",
    sessionPath: payload?.sessionPath ?? "",
    startedAt: payload?.startedAt ?? (/* @__PURE__ */ new Date()).toISOString(),
    readyAt: payload?.readyAt ?? (/* @__PURE__ */ new Date()).toISOString(),
    launcher: payload?.launcher,
    browserPid: payload?.browserPid,
    error: payload?.error,
    hint: payload?.hint,
    status: payload?.status,
    cwd: payload?.cwd,
    repoRoot: payload?.repoRoot,
    idleCloseReason: payload?.idleCloseReason
  };
  writeVdiffWorkerReadiness(readyMessage);
  if (readyChannel) {
    sendVdiffWorkerReadiness(readyChannel, readyMessage);
  }
}
async function launchLiveForegroundWorker(noWindow, diagnosticsDir = process.cwd(), routeOpts) {
  const state = { readiness: null, ready: false };
  const readyChannel = createWorkerReadyChannel(state);
  const workerArgs = [INTERNAL_VDIFF_WORKER_ARG];
  if (routeOpts?.history) {
    workerArgs.push(INTERNAL_VDIFF_HISTORY_ARG);
  }
  if (routeOpts?.historyMax !== void 0) {
    workerArgs.push("-m", String(routeOpts.historyMax));
  }
  if (routeOpts?.stream) {
    workerArgs.push("-s", routeOpts.stream);
  }
  if (noWindow) {
    workerArgs.push("-w");
  }
  const launch = launchDetachedVdiffWorker(
    process.execPath,
    [process.argv[1] ?? "", "vdiff", ...workerArgs],
    readyChannel
  );
  const deadline = Date.now() + INTERNAL_VDIFF_WORKER_BOOTSTRAP_TIMEOUT_MS;
  while (Date.now() < deadline && !state.ready) {
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
  const readiness = state.readiness;
  if (readiness?.ok) {
    launch.closeReadyChannel?.();
    return windowResult(
      readiness.url,
      { ok: readiness.window === "launched", launcher: readiness.launcher, pid: readiness.browserPid, error: readiness.error },
      void 0,
      readiness
    );
  }
  const sessionId = readiness?.sessionId ?? `vdiff-worker-${launch.pid ?? process.pid}`;
  const diagnostics = createWorkerDiagnosticPaths(sessionId, diagnosticsDir);
  if (!state.ready) {
    launch.closeReadyChannel?.();
    terminateDetachedVdiffWorker(launch.pid);
    return workerReadinessTimeoutResult(launch.pid ?? process.pid, sessionId, diagnostics.logPath, diagnostics.sessionPath);
  }
  launch.closeReadyChannel?.();
  return workerBootstrapFailureResult(readiness, launch.pid ?? process.pid, readiness?.error ?? "worker bootstrap failed", sessionId, diagnostics.logPath, diagnostics.sessionPath);
}
function workerBootstrapFailureResult(readiness, workerPid, reason, sessionId, logPath, sessionPath) {
  const failureReadiness = {
    ok: false,
    status: "failed",
    sessionId,
    workerPid,
    url: "",
    mode: "worker",
    window: "unavailable",
    logPath,
    sessionPath,
    startedAt: readiness?.startedAt ?? (/* @__PURE__ */ new Date()).toISOString(),
    readyAt: readiness?.readyAt ?? (/* @__PURE__ */ new Date()).toISOString(),
    error: reason,
    hint: "worker bootstrap failed"
  };
  return windowResult("", { ok: false, error: reason }, void 0, failureReadiness);
}
function workerReadinessTimeoutResult(workerPid, sessionId, logPath, sessionPath) {
  const timeoutReadiness = {
    ok: false,
    status: "timeout",
    sessionId,
    workerPid,
    url: "",
    mode: "worker",
    window: "unavailable",
    logPath,
    sessionPath,
    startedAt: (/* @__PURE__ */ new Date()).toISOString(),
    readyAt: (/* @__PURE__ */ new Date()).toISOString(),
    error: "worker readiness timeout",
    hint: "worker bootstrap timed out"
  };
  return windowResult("", { ok: false, error: timeoutReadiness.error }, void 0, timeoutReadiness);
}
var VDIFF_HISTORY_TOKEN = REVIEW_HISTORY_TOKEN;
function resolveVdiffHistoryDepth(cmdOpts) {
  return resolveReviewHistoryDepth(cmdOpts);
}
function assertHistoryDepthAliasOnly2(ellipsisAlias, cmdOpts) {
  assertHistoryDepthAliasOnly("vdiff", ellipsisAlias, cmdOpts);
}
function resolveVdiffEllipsisAlias(target, cmdOpts) {
  if (!isReviewHistoryAlias(target)) {
    return false;
  }
  if (cmdOpts.html) {
    throw new SodaError({
      sdMessage: "soda: sd vdiff ... is live-serve only and cannot be combined with -o.",
      hint: "Open the live viewer without -o, or export a single commit with `sd vdiff -c <commit> -o <file>`."
    });
  }
  return true;
}
function registerVdiff(globals) {
  return async (targetOrCmdOpts, maybeCmdOpts) => {
    const target = isRuntimeString(targetOrCmdOpts) || targetOrCmdOpts === void 0 ? targetOrCmdOpts : void 0;
    const cmdOpts = isRuntimeString(targetOrCmdOpts) || targetOrCmdOpts === void 0 ? maybeCmdOpts ?? {} : targetOrCmdOpts;
    const capturedDiffPath = cmdOpts.fromDiff;
    let ellipsisAlias = false;
    try {
      ellipsisAlias = resolveVdiffEllipsisAlias(target, cmdOpts);
      assertReviewSourceSelector("vdiff", target, cmdOpts);
      assertHistoryDepthAliasOnly2(ellipsisAlias, cmdOpts);
    } catch (err) {
      handleStandaloneError(err, globals);
    }
    const perf = globals.perf;
    const finishBoot = startPerfMilestone(perf, "boot", { html: Boolean(cmdOpts.html), fromDiff: Boolean(capturedDiffPath), stream: Boolean(cmdOpts.stream) });
    const finishStream = cmdOpts.stream ? startPerfMilestone(perf, "stream", { stream: cmdOpts.stream }) : void 0;
    try {
      const workingDir = invocationWorkingDir(globals);
      if (capturedDiffPath || cmdOpts.stdin) {
        try {
          const bundle = cmdOpts.stdin ? readDiffJson(await readStdin(), "stdin") : readDiffFile(resolveFilesystemArtifactPath(workingDir, capturedDiffPath ?? ""));
          const offlineProviders = {
            getBundle: () => bundle,
            getManifest: () => bundle,
            getFile: void 0,
            getBlame: void 0,
            getSources: void 0,
            getSource: void 0
          };
          const rs = cmdOpts.html ? writeHtmlResult(cmdOpts.html, bundle, workingDir, perf) : await serveResult(offlineProviders, void 0, perf);
          process.stdout.write(formatResult(rs));
        } catch (err) {
          handleStandaloneError(err, globals);
        }
        return;
      }
      if (!ellipsisAlias && isRuntimeString(target) && target.toLowerCase().endsWith(".dpk")) {
        try {
          const dpkPath = path6.isAbsolute(target) ? target : resolveFilesystemArtifactPath(workingDir, target);
          const dpkBundle = applyVdiffSourceMeta(
            resultSetToRecords(await buildDpkDiffResultSet(workingDir, dpkPath, true)),
            { kind: "dpk", id: target, dpkPath }
          );
          const offlineProviders = {
            getBundle: () => dpkBundle,
            getManifest: () => dpkBundle,
            getFile: void 0,
            getBlame: void 0,
            getSources: void 0,
            getSource: void 0
          };
          const rs = cmdOpts.html ? writeHtmlResult(cmdOpts.html, dpkBundle, workingDir, perf) : await serveResult(offlineProviders, void 0, perf);
          process.stdout.write(formatResult(rs));
        } catch (err) {
          handleStandaloneError(err, globals);
        }
        return;
      }
      const runRepoCommand = cmdOpts.internalWorker ? runLiveReadCommand : runDiagnosticCommand;
      return await runRepoCommand("vdiff", globals, async (ctx) => {
        const noWindow = Boolean(cmdOpts.noWindow) || cmdOpts.window === false;
        const resolvedSource = ellipsisAlias ? void 0 : resolveReviewSource(ctx, target, cmdOpts);
        const activeDiffOptions = ellipsisAlias ? { c: (
          /* SAFETY: asserted as string | undefined. */
          void 0
        ), stream: (
          /* SAFETY: asserted as string | undefined. */
          void 0
        ) } : { c: resolvedSource?.c ?? cmdOpts.c, stream: resolvedSource?.stream ?? cmdOpts.stream };
        const committedPreviewMode = Boolean(cmdOpts.c || (resolvedSource?.kind === "commit" || resolvedSource?.kind === "changelist"));
        if (!cmdOpts.html && !committedPreviewMode && !cmdOpts.internalWorker) {
          return launchLiveForegroundWorker(noWindow, path6.join(ctx.workspaceDir, "vdiff"), { stream: activeDiffOptions.stream, historyMax: cmdOpts.m !== void 0 ? resolveVdiffHistoryDepth(cmdOpts) : void 0, history: ellipsisAlias });
        }
        const providers = createVdiffProviders({
          ctx,
          activeDiffOptions,
          resolvedSource,
          committedPreviewMode,
          ellipsisAlias,
          historyDepth: resolveVdiffHistoryDepth(cmdOpts),
          perf,
          operations: createVdiffProviderOperations()
        });
        if (cmdOpts.html) {
          const rs = writeHtmlResult(cmdOpts.html, await providers.getBundle(), invocationWorkingDir(ctx.globals), perf);
          return rs;
        }
        const controller = new ReviewController(
          providers,
          (action) => handleVdiffAction(ctx, action, providers.getManifest)
        );
        let controllerQueue = Promise.resolve();
        const enqueueController = (operation) => {
          const result = controllerQueue.then(operation);
          controllerQueue = result.then(() => void 0, () => void 0);
          return result;
        };
        const controlledProviders = {
          ...providers,
          getManifest: async () => {
            await enqueueController(() => controller.refresh());
            const snapshot = controller.snapshot();
            if (snapshot.error) {
              throw new Error(snapshot.error);
            }
            return snapshot.records;
          },
          getSource: providers.getSource ? async (id) => {
            await enqueueController(() => controller.selectSource(id));
            return controller.snapshot().records;
          } : void 0
        };
        const readyChannel = cmdOpts.internalWorker ? workerReadyChannelFromFd() : void 0;
        const liveExtras = {
          layoutDir: path6.join(ctx.workspaceDir, "vdiff"),
          // Runtime-owned Live: watch the working tree, not the browser.
          watchRoots: [ctx.repoRoot],
          // Auto-Live only for the mutable working set. Stream and commit
          // previews stay manual so a frozen review does not thrash.
          liveDefault: !activeDiffOptions.stream && !committedPreviewMode
        };
        if (ellipsisAlias) {
          liveExtras.historyMode = true;
          liveExtras.getSources = providers.getSources;
          liveExtras.getSource = controlledProviders.getSource;
        }
        return serveResult(
          controlledProviders,
          async (action) => {
            await enqueueController(() => controller.dispatch(action));
            return controller.snapshot().records;
          },
          perf,
          readyChannel,
          noWindow,
          path6.join(ctx.workspaceDir, "vdiff"),
          liveExtras
        );
      });
    } finally {
      finishBoot?.();
      finishStream?.();
    }
  };
}
function workerReadyChannelFromFd() {
  return {
    write(chunk) {
      try {
        fs.writeSync(INTERNAL_VDIFF_WORKER_READY_CHANNEL_FD, chunk);
        return true;
      } catch {
        return false;
      }
    }
  };
}
function writeHtmlResult(htmlPath, bundle, cwd = process.cwd(), perf) {
  const finishBundle = startPerfMilestone(perf, "bundle", { htmlPath });
  try {
    const outPath = path6.resolve(cwd, htmlPath);
    fs.mkdirSync(path6.dirname(outPath), { recursive: true });
    const finishResolveContent = startPerfMilestone(perf, "vdiff:resolve-content-references");
    let normalizedBundle;
    try {
      normalizedBundle = resolveContentReferences(bundle);
    } finally {
      finishResolveContent?.();
    }
    const finishHtmlWrite = startPerfMilestone(perf, "vdiff:html-write");
    try {
      fs.writeFileSync(outPath, renderVdiffHtml(normalizedBundle, void 0, { perfEnabled: Boolean(perf) }), "utf8");
    } finally {
      finishHtmlWrite?.();
    }
    const displayPath = path6.relative(cwd, outPath).split(path6.sep).join("/") || outPath;
    const rs = new ResultSet("vdiff");
    rs.addRecord(
      [
        { tag: "path", value: displayPath },
        { tag: "recordCount", value: bundle.length }
      ],
      `${displayPath} - visual diff written`
    );
    return rs;
  } finally {
    finishBundle?.();
  }
}
var USE_PROGRESSIVE_LAUNCHER = true;
async function serveResult(providers, handleAction, perf, readyChannel, noWindow = false, diagnosticsDir = process.cwd(), extra) {
  return USE_PROGRESSIVE_LAUNCHER ? serveProgressive(providers, handleAction, perf, readyChannel, noWindow, diagnosticsDir, extra) : serveLegacy(providers, handleAction, perf, extra);
}
async function serveProgressive(providers, handleAction, perf, readyChannel, noWindow = false, diagnosticsDir = process.cwd(), extra) {
  const getBundle = providers.getManifest;
  const getFile = providers.getFile;
  const getBlame = providers.getBlame;
  let firstUsed = false;
  let firstBundle;
  const computeFirst = () => {
    if (!firstBundle) {
      firstBundle = Promise.resolve(getBundle());
    }
    return firstBundle;
  };
  const seededGetBundle = () => {
    if (!firstUsed) {
      firstUsed = true;
      return computeFirst();
    }
    return getBundle();
  };
  const finishServer = startPerfMilestone(perf, "server", { mode: "progressive" });
  let boundSession = null;
  const disposeBound = () => {
    tryDisposeBoundReviewSession(boundSession);
    boundSession = null;
  };
  const server = await startVdiffServer(seededGetBundle, handleAction, {
    onIdleClose: () => {
      disposeBound();
      process.exit(0);
    },
    shellFirst: true,
    getFile,
    getBlame,
    perf,
    onNote: async (input) => {
      const bound = boundSession;
      if (!bound) {
        throw new Error("review notes are unavailable until a soda workspace session binds");
      }
      const actor = input.actor?.trim() || "human";
      const action = input.action ?? "note";
      let task;
      if (action === "resolve") {
        if (!input.taskId?.trim()) {
          throw new Error("taskId is required to resolve a thread");
        }
        const mutationInput = {
          workspaceDir: bound.workspaceDir,
          sessionId: bound.sessionId,
          taskId: input.taskId,
          actor
        };
        if (input.body?.trim()) {
          mutationInput.message = input.body.trim();
        }
        task = resolveReviewTask(mutationInput);
      } else if (action === "abandon") {
        if (!input.taskId?.trim()) {
          throw new Error("taskId is required to abandon a thread");
        }
        const mutationInput = {
          workspaceDir: bound.workspaceDir,
          sessionId: bound.sessionId,
          taskId: input.taskId,
          actor
        };
        if (input.body?.trim()) {
          mutationInput.message = input.body.trim();
        }
        task = abandonReviewTask(mutationInput);
      } else {
        const anchor = normalizeReviewTaskAnchor({
          file: input.file,
          line: input.line,
          hunkId: input.hunkId
        });
        if (!input.body?.trim()) {
          throw new Error("note body is required");
        }
        const postInput = {
          workspaceDir: bound.workspaceDir,
          sessionId: bound.sessionId,
          body: input.body,
          actor
        };
        if (input.taskId?.trim()) {
          postInput.taskId = input.taskId;
        }
        if (anchor) {
          postInput.anchor = anchor;
        }
        task = postReviewTask(postInput);
      }
      const session = readReviewSession(bound.workspaceDir, bound.sessionId);
      const data = {
        taskId: task.taskId,
        threadId: task.threadId ?? task.taskId,
        status: task.status,
        state: task.state,
        queue: task.queue,
        body: task.body,
        messages: task.messages,
        openTaskCount: session?.manifest.openTaskCount ?? 0,
        rev: session?.manifest.rev ?? 0,
        threadRev: reviewThreadRevision(bound.workspaceDir, bound.sessionId),
        sessionId: bound.sessionId
      };
      if (task.anchor) {
        data.anchor = task.anchor;
      }
      return data;
    },
    getThreads: async () => {
      const bound = boundSession;
      if (!bound) {
        throw new Error("review threads are unavailable until a soda workspace session binds");
      }
      const threads = listReviewTasks({
        workspaceDir: bound.workspaceDir,
        sessionId: bound.sessionId
      });
      const result = {
        threads,
        threadRev: reviewThreadRevision(bound.workspaceDir, bound.sessionId),
        sessionId: bound.sessionId
      };
      return result;
    },
    getThreadRevision: () => {
      const bound = boundSession;
      if (!bound) {
        return 0;
      }
      return reviewThreadRevision(bound.workspaceDir, bound.sessionId);
    },
    getPendingNavigate: () => {
      const bound = boundSession;
      if (!bound) {
        return null;
      }
      return readPendingReviewNavigate(bound.workspaceDir, bound.sessionId);
    },
    onNavigateAck: (input) => {
      const bound = boundSession;
      if (!bound) {
        return;
      }
      const ackInput = {
        workspaceDir: bound.workspaceDir,
        sessionId: bound.sessionId,
        commandId: input.commandId,
        status: input.status
      };
      if (input.error) {
        ackInput.error = input.error;
      }
      ackReviewNavigateCommand(ackInput);
    },
    ...extra
  });
  installShutdown(server, disposeBound);
  const sessionId = `vdiff-worker-${process.pid}`;
  const diagnostics = createWorkerDiagnosticPaths(sessionId, diagnosticsDir);
  try {
    const startedAt = (/* @__PURE__ */ new Date()).toISOString();
    boundSession = tryBindReviewSession({
      sessionId,
      surface: "vdiff",
      cwd: diagnosticsDir,
      runtime: {
        kind: "vdiff-worker",
        pid: process.pid,
        url: server.url,
        startedAt,
        heartbeatAt: startedAt,
        // vdiff browser applies agent navigation via /live + /navigate.
        capabilities: ["navigate"]
      }
    });
    void computeFirst().then((records) => {
      tryRefreshReviewSessionStructure(boundSession, records);
    });
    const readiness = readyChannel ? {
      ok: true,
      status: "ready",
      sessionId,
      workerPid: process.pid,
      url: server.url,
      mode: "worker",
      window: noWindow ? "skipped" : "launching",
      logPath: diagnostics.logPath,
      // Diagnostic readiness file stays a loose JSON path. The unified agent
      // session lives under .sd/review/sessions and is listed by sd review.
      sessionPath: diagnostics.sessionPath,
      startedAt,
      readyAt: startedAt,
      cwd: diagnosticsDir
    } : void 0;
    if (readiness) {
      emitWorkerReadiness(readyChannel, readiness);
      if (!noWindow) {
        void launchVdiffWindow(server.url).then((windowLaunch) => {
          emitWorkerReadiness(void 0, {
            ...readiness,
            window: windowLaunch.ok ? "launched" : "unavailable",
            launcher: windowLaunch.launcher,
            browserPid: windowLaunch.pid,
            error: windowLaunch.ok ? void 0 : windowLaunch.error
          });
        });
      }
    } else {
      const finishWindow = startPerfMilestone(perf, "window", { mode: "progressive" });
      try {
        const windowLaunch = await launchVdiffWindow(server.url);
        await computeFirst();
        const rs2 = windowResult(server.url, windowLaunch, void 0, {
          ok: true,
          sessionId,
          workerPid: process.pid,
          url: server.url,
          mode: "launch",
          window: windowLaunch.ok ? "launched" : "unavailable",
          logPath: diagnostics.logPath,
          sessionPath: diagnostics.sessionPath,
          startedAt,
          readyAt: (/* @__PURE__ */ new Date()).toISOString(),
          launcher: windowLaunch.launcher,
          browserPid: windowLaunch.pid,
          cwd: diagnosticsDir
        }, boundSession?.sessionDir);
        return rs2;
      } finally {
        finishWindow?.();
      }
    }
    const rs = windowResult(server.url, { ok: false }, void 0, readiness, boundSession?.sessionDir);
    return rs;
  } finally {
    finishServer?.();
  }
}
async function serveLegacy(providers, handleAction, perf, extra) {
  const getBundle = providers.getManifest;
  const getFile = providers.getFile;
  const getBlame = providers.getBlame;
  const seed = await getBundle();
  let seedUsed = false;
  const seededGetBundle = () => {
    if (!seedUsed) {
      seedUsed = true;
      return seed;
    }
    return getBundle();
  };
  const finishServer = startPerfMilestone(perf, "server", { mode: "legacy" });
  const finishWindow = startPerfMilestone(perf, "window", { mode: "legacy" });
  const server = await startVdiffServer(seededGetBundle, handleAction, {
    onIdleClose: () => process.exit(0),
    getFile,
    getBlame,
    perf,
    ...extra
  });
  installShutdown(server);
  try {
    const windowLaunch = await launchVdiffWindow(server.url);
    const rs = windowResult(server.url, windowLaunch);
    return rs;
  } finally {
    finishWindow?.();
    finishServer?.();
  }
}
function installShutdown(server, onShutdown) {
  process.once("SIGINT", () => {
    onShutdown?.();
    void server.close().finally(() => process.exit(0));
  });
}
function windowResult(url, windowLaunch, recordCount, readiness, reviewSessionDir2) {
  const rs = new ResultSet("vdiff");
  const resolvedWindow = readiness?.window ?? (windowLaunch.ok ? "launched" : "unavailable");
  const resolvedLauncher = readiness?.launcher ?? windowLaunch.launcher;
  const resolvedPid = readiness?.browserPid ?? windowLaunch.pid;
  rs.addRecord(
    [
      { tag: "url", value: url },
      { tag: "window", value: resolvedWindow },
      ...resolvedLauncher ? [{ tag: "launcher", value: resolvedLauncher }] : [],
      ...resolvedPid ? [{ tag: "pid", value: resolvedPid }] : [],
      ...isRuntimeNumber(recordCount) ? [{ tag: "recordCount", value: recordCount }] : [],
      ...readiness?.sessionId ? [{ tag: "sessionId", value: readiness.sessionId }] : [],
      ...isRuntimeNumber(readiness?.workerPid) ? [{ tag: "workerPid", value: readiness.workerPid }] : [],
      ...readiness?.logPath ? [{ tag: "logPath", value: readiness.logPath }] : [],
      ...readiness?.sessionPath ? [{ tag: "sessionPath", value: readiness.sessionPath }] : [],
      ...reviewSessionDir2 ? [{ tag: "reviewSessionDir", value: reviewSessionDir2 }] : []
    ],
    windowMessage(url, windowLaunch, readiness)
  );
  return rs;
}
function windowMessage(url, windowLaunch, readiness) {
  if (readiness?.ok && readiness.window === "launched") {
    return `sd vdiff opened an app window with ${readiness.launcher ?? windowLaunch.launcher ?? "the detached worker"}.`;
  }
  if (readiness?.ok === false || readiness?.status === "timeout" || readiness?.status === "failed") {
    return `sd vdiff worker bootstrap ${readiness.status ?? "failed"}.
${readiness.error ?? "unknown error"}
Session: ${readiness.sessionId}
Log: ${readiness.logPath || "unavailable"}`;
  }
  const reason = `Could not open an app window: ${windowLaunch.error ?? "unknown error"}`;
  return `sd vdiff serving ${url}
${reason}
Open that URL manually. Press Ctrl+C to stop.`;
}
async function handleVdiffAction(ctx, raw, getBundle) {
  if (!isRecord(raw)) {
    throw new SodaError({ sdMessage: "soda: invalid vdiff action payload." });
  }
  await withUnsubmitGuard(ctx.workspaceDir, async () => {
    assertUnsubmitRecoveryAccess(ctx.workspaceDir, ctx.wtName);
    await applyVdiffAction(ctx, raw);
  });
  return getBundle();
}
async function applyVdiffAction(ctx, raw) {
  if (raw.action === "assign") {
    await moveFilesToChangelist(ctx, stringField(raw, "cl"), stringArrayField(raw, "files").map((file) => vdiffPathToAbs(ctx, file)));
    return;
  }
  if (raw.action === "chunk") {
    await moveChunkToChangelist(ctx, stringField(raw, "cl"), vdiffPathToAbs(ctx, stringField(raw, "file")), numberField(raw, "line"));
    return;
  }
  if (raw.action === "revert") {
    const files = stringArrayField(raw, "files");
    if (files.length === 0) {
      throw new SodaError({ sdMessage: "soda: vdiff revert action needs at least one file." });
    }
    await revertOpenedFiles(ctx, files.map((file) => vdiffPathToAbs(ctx, file)), {});
    return;
  }
  if (raw.action === "revertCl") {
    await revertOpenedFiles(ctx, [], { c: stringField(raw, "cl"), a: true });
    return;
  }
  if (raw.action === "submitCl") {
    await submitChangelist(ctx, { c: stringField(raw, "cl") });
    return;
  }
  if (raw.action === "resolveTakeRef") {
    await resolveTakeRef(ctx, stringField(raw, "path"), stringField(raw, "ref"));
    return;
  }
  if (raw.action === "resolveTakeChunk") {
    await resolveTakeChunk(ctx, stringField(raw, "path"), stringField(raw, "chunk"), stringField(raw, "ref"));
    return;
  }
  throw new SodaError({ sdMessage: `soda: unknown vdiff action ${String(raw.action)}.` });
}
async function resolveTakeRef(ctx, file, ref) {
  const repoRel = mergePathToRepoRel(ctx, file);
  await withLock(ctx.workspaceDir, async () => {
    assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "resolving");
    applyResolution(ctx, { kind: "take-ref", path: repoRel, ref });
  });
}
async function resolveTakeChunk(ctx, file, chunkId, ref) {
  const repoRel = mergePathToRepoRel(ctx, file);
  await withLock(ctx.workspaceDir, async () => {
    assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "resolving");
    applyResolution(ctx, { kind: "take-chunk-ref", path: repoRel, chunkId, ref });
  });
}
function vdiffPathToAbs(ctx, file) {
  return path6.isAbsolute(file) ? file : path6.join(ctx.repoRoot, file);
}
function mergePathToRepoRel(ctx, file) {
  const abs = path6.isAbsolute(file) ? file : path6.join(ctx.repoRoot, file);
  return repoRelative(abs, ctx);
}
async function moveFilesToChangelist(ctx, target, files) {
  if (!isValidPendingClName(target)) {
    throw invalidPendingClName(target);
  }
  if (files.length === 0) {
    throw new SodaError({ sdMessage: "soda: vdiff assign action needs at least one file." });
  }
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    ensureChangelist(state, target === DEFAULT_CL ? DEFAULT_CL : target);
    const seen = /* @__PURE__ */ new Set();
    for (const file of files) {
      const abs = resolveFileArg(file, ctx);
      const key = normalizePath(abs);
      if (seen.has(key)) {
        continue;
      }
      seen.add(key);
      const opened = findOpenedFile(state, abs);
      if (!opened) {
        throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
      }
      if (opened.cl === target) {
        continue;
      }
      const src = state.changelists[opened.cl];
      src.files = src.files.filter((f) => normalizePath(f.workspacePath) !== key);
      src.updatedAt = (/* @__PURE__ */ new Date()).toISOString();
      dropAssignments(state.chunkOwnership, opened.file.depotPath, opened.cl);
      opened.file.auto = false;
      state.changelists[target].files.push(opened.file);
      state.changelists[target].updatedAt = (/* @__PURE__ */ new Date()).toISOString();
    }
    pruneEmptyNamedChangelists(state);
  });
}
async function moveChunkToChangelist(ctx, target, file, line) {
  if (!isValidPendingClName(target)) {
    throw invalidPendingClName(target);
  }
  if (line < 1) {
    throw new SodaError({ sdMessage: `soda: invalid line range ${line}-${line}.` });
  }
  const abs = resolveFileArg(file, ctx);
  const depot = toDepotPath(abs, ctx);
  const rel = path6.relative(ctx.repoRoot, abs).split(path6.sep).join("/");
  if (!fs.existsSync(abs)) {
    throw new SodaError({ sdMessage: `soda: ${file} does not exist.` });
  }
  const headBytes = readHeadWorktreeForm(ctx.repoRoot, rel);
  if (headBytes === null) {
    throw new SodaError({ sdMessage: `soda: ${file} has no HEAD version; chunk assignment needs an existing text file.` });
  }
  const workBytes = fs.readFileSync(abs);
  const lo = line - 1;
  const hi = line;
  const selected = changeSegments(headBytes, workBytes).filter((segment) => {
    const segLo = segment.workStart;
    const segHi = segment.workStart + Math.max(segment.newLines.length, 1);
    return segLo < hi && lo < segHi;
  });
  if (selected.length === 0) {
    throw new SodaError({ sdMessage: `soda: no changed lines in ${file} within ${line}-${line}.` });
  }
  if (target === DEFAULT_CL) {
    await moveChunkToDefaultChangelist(ctx, depot, selected);
    return;
  }
  const assignments = selected.map((segment) => ({
    headStart: segment.headStart,
    headLines: segment.headLines.length,
    cl: target,
    sig: chunkSignature(segment.headLines, segment.newLines)
  }));
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const ownership = state.chunkOwnership ?? {};
    const existing = ownership[depot] ?? [];
    const keep = existing.filter(
      (assignment) => !assignments.some((next) => next.headStart === assignment.headStart && next.headLines === assignment.headLines)
    );
    ownership[depot] = [...keep, ...assignments];
    state.chunkOwnership = ownership;
    ensureChangelist(state, target);
    const alreadyInTarget = state.changelists[target].files.some((f) => f.depotPath === depot);
    if (!alreadyInTarget) {
      const found = findOpenedFile(state, abs);
      state.changelists[target].files.push({
        workspacePath: abs,
        depotPath: depot,
        action: "edit",
        type: found?.file.type ?? "text",
        haveRev: found?.file.haveRev ?? "head",
        openedAt: (/* @__PURE__ */ new Date()).toISOString(),
        auto: false
      });
      state.changelists[target].updatedAt = (/* @__PURE__ */ new Date()).toISOString();
    }
    pruneEmptyNamedChangelists(state);
  });
}
async function moveChunkToDefaultChangelist(ctx, depot, selected) {
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const ownership = state.chunkOwnership;
    if (!ownership?.[depot]) {
      return;
    }
    const matches = (assignment) => selected.some(
      (segment) => assignment.headStart === segment.headStart && assignment.headLines === segment.headLines.length || assignment.sig !== void 0 && assignment.sig === chunkSignature(segment.headLines, segment.newLines)
    );
    const affectedCls = new Set(ownership[depot].filter(matches).map((assignment) => assignment.cl));
    const remaining = ownership[depot].filter((assignment) => !matches(assignment));
    if (remaining.length > 0) {
      ownership[depot] = remaining;
    } else {
      delete ownership[depot];
    }
    for (const cl of affectedCls) {
      const stillOwns = ownership[depot]?.some((assignment) => assignment.cl === cl);
      if (!stillOwns && state.changelists[cl]) {
        state.changelists[cl].files = state.changelists[cl].files.filter((file) => file.depotPath !== depot);
        state.changelists[cl].updatedAt = (/* @__PURE__ */ new Date()).toISOString();
      }
    }
    pruneEmptyNamedChangelists(state);
  });
}
function isRecord(value) {
  return isObjectOrNull(value) && value !== null && !Array.isArray(value);
}
function stringField(record, key) {
  const value = record[key];
  if (!isRuntimeString(value) || value.trim() === "") {
    throw new SodaError({ sdMessage: `soda: vdiff action field ${key} must be a non-empty string.` });
  }
  return value.trim();
}
function stringArrayField(record, key) {
  const value = record[key];
  if (!Array.isArray(value)) {
    throw new SodaError({ sdMessage: `soda: vdiff action field ${key} must be a non-empty string array.` });
  }
  const items = [];
  for (const item of value) {
    if (!isRuntimeString(item) || item.trim() === "") {
      throw new SodaError({ sdMessage: `soda: vdiff action field ${key} must be a non-empty string array.` });
    }
    items.push(item.trim());
  }
  return items;
}
function numberField(record, key) {
  const value = record[key];
  if (!isRuntimeNumber(value) || !Number.isInteger(value)) {
    throw new SodaError({ sdMessage: `soda: vdiff action field ${key} must be an integer.` });
  }
  return value;
}
function handleStandaloneError(err, _globals) {
  if (err instanceof SodaError) {
    process.stdout.write(formatErrorJson("vdiff", err));
    process.exit(err.exitCode);
  }
  const msg = err instanceof Error ? err.message : String(err);
  process.stderr.write(`soda: internal error: ${msg}
`);
  process.exit(2);
}

export {
  normalizeVdiffRecords,
  formatReviewFileCompleteness,
  buildReviewPathTree,
  flattenReviewPathTree,
  createReviewFsWatch,
  readDiffFile,
  readDiffJson,
  readStdin,
  resolveReviewSource,
  assertReviewSourceSelector,
  resolveReviewHistoryDepth,
  assertHistoryDepthAliasOnly,
  isReviewHistoryAlias,
  createVdiffProviderOperations,
  applyVdiffSourceMeta,
  resultSetToRecords,
  createVdiffProviders,
  ReviewController,
  tryBindReviewSession,
  tryRefreshReviewSessionStructure,
  tryDisposeBoundReviewSession,
  INTERNAL_VDIFF_WORKER_ARG,
  INTERNAL_VDIFF_HISTORY_ARG,
  emitWorkerReadiness,
  VDIFF_HISTORY_TOKEN,
  resolveVdiffHistoryDepth,
  assertHistoryDepthAliasOnly2,
  resolveVdiffEllipsisAlias,
  registerVdiff,
  workerReadyChannelFromFd,
  handleVdiffAction
};
