use std::fmt;

use serde::Serialize;
use serde_json::{Map, Value};

#[derive(Debug, Eq, PartialEq)]
pub enum ReviewHtmlError {
    Invalid(String),
}

impl fmt::Display for ReviewHtmlError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for ReviewHtmlError {}

#[derive(Serialize)]
struct ReviewFile {
    path: String,
    action: String,
    cl: String,
    diff: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    merge: Option<ReviewMerge>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewMerge {
    current_name: String,
    other_name: String,
    result: Option<String>,
    chunks: Vec<ReviewMergeChunk>,
}

#[derive(Serialize)]
struct ReviewMergeChunk {
    chunk: String,
    ordinal: u64,
    status: String,
    accepted: Option<String>,
    base: Option<String>,
    current: Option<String>,
    other: Option<String>,
}

pub fn render_review_html(records: &[Value], title: &str) -> Result<String, ReviewHtmlError> {
    render_html(records, title, false, false, 0)
}

pub fn render_live_review_html(records: &[Value], title: &str) -> Result<String, ReviewHtmlError> {
    render_live_review_html_at_revision(records, title, 0)
}

pub fn render_live_review_html_at_revision(
    records: &[Value],
    title: &str,
    revision: u64,
) -> Result<String, ReviewHtmlError> {
    render_html(records, title, true, false, revision)
}

pub fn render_live_history_review_html_at_revision(
    records: &[Value],
    title: &str,
    revision: u64,
) -> Result<String, ReviewHtmlError> {
    render_html(records, title, true, true, revision)
}

fn render_html(
    records: &[Value],
    title: &str,
    live: bool,
    history_mode: bool,
    revision: u64,
) -> Result<String, ReviewHtmlError> {
    let files = collect_files(records)?;
    let source_meta = records
        .iter()
        .find(|record| record.get("kind").and_then(Value::as_str) == Some("meta"));
    let source_kind = source_meta
        .and_then(|record| record.get("sourceKind"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let source_id = source_meta
        .and_then(|record| record.get("sourceId"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let read_only = matches!(source_kind, "commit" | "stream" | "dpk");
    let source_label = match source_kind {
        "commit" if !source_id.is_empty() => {
            format!("Commit {}", &source_id[..source_id.len().min(10)])
        }
        "stream" if !source_id.is_empty() => format!("Stream {source_id}"),
        "dpk" if !source_id.is_empty() => format!("DPK {source_id}"),
        _ => "Working tree".to_owned(),
    };
    let json = serde_json::to_string(&files).map_err(|error| {
        ReviewHtmlError::Invalid(format!(
            "soda: review HTML records could not be serialized: {error}"
        ))
    })?;

    let mut html = String::new();
    html.push_str("<!doctype html>\n<html lang=\"en\">\n<head>\n");
    html.push_str("<meta charset=\"utf-8\">\n");
    html.push_str("<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n");
    html.push_str("<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src 'none'; connect-src '");
    html.push_str(if live { "self" } else { "none" });
    html.push_str("'; object-src 'none'; base-uri 'none'\">\n");
    html.push_str("<title>");
    html.push_str(&escape_html(title));
    html.push_str("</title>\n");
    html.push_str(
        r#"<style>
:root{color-scheme:dark;--bg:#0d1117;--panel:#161b22;--border:#30363d;--fg:#e6edf3;--muted:#8b949e;--accent:#58a6ff;--selected:#1f6feb33}
*{box-sizing:border-box}
html,body{height:100%;margin:0}
body{display:grid;background:var(--bg);color:var(--fg);font:13px system-ui,-apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif}
aside{display:flex;min-height:0;flex-direction:column;border-right:1px solid var(--border);background:var(--panel)}
.review-title{margin:0;padding:14px 16px;border-bottom:1px solid var(--border);font-size:14px}
#history-pane{display:flex;min-height:0;flex-direction:column;border-right:1px solid var(--border);background:var(--panel)}
#history-list{display:flex;min-height:0;flex:1;flex-direction:column;gap:3px;padding:8px;overflow:auto}
.history-source{padding:7px 9px;border:1px solid transparent;border-radius:6px;background:transparent;color:var(--fg);text-align:left;cursor:pointer}
.history-source:hover{background:#ffffff0a}
.history-source[aria-current="true"]{border-color:#388bfd66;background:var(--selected)}
.history-source strong,.history-source span{display:block;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.history-source span{margin-top:3px;color:var(--muted);font-size:11px}
.history-empty{padding:10px;color:var(--muted)}
#file-search-wrap{display:flex;flex-direction:column;gap:4px;padding:8px;border-bottom:1px solid var(--border)}
#file-search{width:100%;padding:6px 8px;border:1px solid var(--border);border-radius:6px;background:var(--bg);color:var(--fg);font:12px system-ui,-apple-system,BlinkMacSystemFont,\"Segoe UI\",sans-serif}
#file-search:focus{outline:1px solid var(--accent);outline-offset:0}
#file-completeness{color:var(--muted);font-size:11px;font-variant-numeric:tabular-nums}
#file-list{display:flex;flex:1;min-height:0;margin:0;padding:8px;overflow:auto;flex-direction:column;gap:3px;list-style:none}
.path-dir-button,.file-button{width:100%;padding:6px 9px;border:1px solid transparent;border-radius:6px;background:transparent;color:var(--fg);font:12px ui-monospace,SFMono-Regular,Consolas,monospace;text-align:left;cursor:pointer}
.path-dir-button{display:flex;align-items:center;gap:6px;color:var(--muted)}
.path-dir-button:hover{background:#ffffff0a;color:var(--fg)}
.path-dir-twist{width:10px;flex:0 0 10px}
.path-dir-name{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-weight:600}
.path-dir-count{margin-left:auto;flex-shrink:0;font-size:11px}
.file-button{display:flex;align-items:center;gap:6px;overflow:hidden;white-space:nowrap}
.file-name{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.file-cl{margin-left:auto;flex-shrink:0;color:var(--muted);font-size:11px}
.file-button:hover{background:#ffffff0a}
.file-button[aria-current="true"]{border-color:#388bfd66;background:var(--selected)}
main{display:flex;min-width:0;min-height:0;flex-direction:column}
.toolbar{display:flex;align-items:center;gap:8px;padding:9px 12px;border-bottom:1px solid var(--border);background:var(--panel)}
.toolbar button{padding:5px 10px;border:1px solid var(--border);border-radius:6px;background:var(--bg);color:var(--fg);cursor:pointer}
.toolbar button:disabled{opacity:.45;cursor:default}
#file-position{color:var(--muted);font-variant-numeric:tabular-nums}
#review-stream{min-height:0;flex:1;padding:12px 28px 24px 16px;overflow:auto;scroll-behavior:smooth}
.review-stream-file-section{margin:0 0 12px;border:1px solid var(--border);border-radius:9px;overflow:hidden;background:var(--bg);scroll-margin-top:12px}
.review-stream-file-section.active-file{border-color:#388bfd99}
.review-stream-file-header{display:flex;align-items:baseline;justify-content:space-between;gap:10px;padding:9px 12px;border-bottom:1px solid var(--border);background:var(--panel)}
.review-stream-file-path{margin:0;font:600 13px ui-monospace,SFMono-Regular,Consolas,monospace;overflow-wrap:anywhere}
.review-stream-file-meta{flex-shrink:0;color:var(--muted);font-size:11px}
.review-actions{display:flex;flex-wrap:wrap;gap:6px;padding:8px 12px;border-bottom:1px solid var(--border)}
.review-actions button,.review-thread button{padding:4px 8px;border:1px solid var(--border);border-radius:5px;background:var(--panel);color:var(--fg);cursor:pointer}
.review-actions button:disabled{opacity:.5;cursor:default}
#action-status{color:var(--muted);overflow-wrap:anywhere}
#review-threads{flex:1;min-height:0;padding:8px 12px;border-top:1px solid var(--border);overflow-y:auto}
.review-thread{padding:8px 0;border-bottom:1px solid var(--border);overflow-wrap:anywhere}
.review-thread p{margin:4px 0;white-space:pre-wrap}
.review-blame{padding:12px;overflow:auto;white-space:pre-wrap;font:12px/1.5 ui-monospace,SFMono-Regular,Consolas,monospace}
.review-stream-file-diff{margin:0;padding:12px;overflow:auto;font:12px/1.5 ui-monospace,SFMono-Regular,Consolas,monospace;tab-size:4;white-space:pre}
.review-stream-merge{padding:12px;display:grid;gap:12px}
.review-stream-merge-chunk{border:1px solid var(--border);border-radius:6px;padding:9px;display:grid;gap:7px}
.review-stream-merge-sides{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:8px}
.review-stream-merge-sides pre,.review-stream-merge-result{margin:4px 0 0;white-space:pre-wrap;overflow-wrap:anywhere;font:12px/1.5 ui-monospace,SFMono-Regular,Consolas,monospace}
#empty{margin:auto;color:var(--muted)}
@media(max-width:700px){body{grid-template-columns:1fr!important;grid-template-rows:minmax(150px,34vh) minmax(0,1fr)}body.history-mode{grid-template-rows:minmax(120px,24vh) minmax(150px,30vh) minmax(0,1fr)}#history-pane,aside{border-right:0;border-bottom:1px solid var(--border)}}
</style>
</head>
"#,
    );
    html.push_str("<body");
    if history_mode {
        html.push_str(" class=\"history-mode\"");
    }
    html.push_str(" style=\"grid-template-columns:");
    html.push_str(if history_mode {
        "minmax(190px,24vw) minmax(220px,28vw) minmax(0,1fr)"
    } else {
        "minmax(220px,28vw) minmax(0,1fr)"
    });
    html.push_str("\" data-file-count=\"");
    html.push_str(&files.len().to_string());
    if history_mode {
        html.push_str("\" data-review-read-only=\"");
        html.push_str(if read_only { "true" } else { "false" });
    }
    html.push_str("\">\n");
    if history_mode {
        html.push_str(
            r#"<nav id="history-pane" aria-label="Submitted history">
  <h1 class="review-title">History</h1>
  <div id="history-list"><div class="history-empty">Loading history…</div></div>
</nav>
"#,
        );
    }
    html.push_str(
        r#"<aside aria-label="Changed files">
  <h1 class="review-title">Files</h1>
  <div id="file-search-wrap">
    <input id="file-search" type="search" placeholder="Search files" autocomplete="off" spellcheck="false" aria-label="Search files">
    <div id="file-completeness" aria-live="polite"></div>
  </div>
  <ol id="file-list"></ol>
"#,
    );
    if live {
        html.push_str("  <div id=\"review-threads\" aria-label=\"Review threads\"></div>\n");
    }
    html.push_str(
        r#"</aside>
<main>
  <div class="toolbar">
"#,
    );
    if live {
        html.push_str("    <button type=\"button\" id=\"refresh-review\">Refresh</button>\n");
        html.push_str("    <button type=\"button\" id=\"toggle-live-review\"></button>\n");
        html.push_str(
            "    <span id=\"action-status\" role=\"status\" aria-live=\"polite\"></span>\n",
        );
    }
    if history_mode {
        html.push_str("\n    <span id=\"review-source\">");
        html.push_str(&escape_html(&source_label));
        html.push_str("</span>");
    }
    html.push_str(
        r#"
    <button type="button" id="previous-file" aria-label="Previous file">Previous</button>
    <button type="button" id="next-file" aria-label="Next file">Next</button>
    <span id="file-position" aria-live="polite"></span>
  </div>
  <div id="review-stream" aria-label="Review stream"></div>
  <p id="empty" hidden>No changed files</p>
</main>
<script type="application/json" id="sd-review-data">"#,
    );
    html.push_str(&escape_json_for_html(&json));
    let active_source = serde_json::to_string(source_id).map_err(|error| {
        ReviewHtmlError::Invalid(format!(
            "soda: review source id could not be serialized: {error}"
        ))
    })?;
    html.push_str(
        r#"</script>
<script>
(() => {
  "use strict";
  let files = JSON.parse(document.getElementById("sd-review-data").textContent || "[]");
  const list = document.getElementById("file-list");
  const stream = document.getElementById("review-stream");
  const position = document.getElementById("file-position");
  const empty = document.getElementById("empty");
  const previous = document.getElementById("previous-file");
  const next = document.getElementById("next-file");
  const fileSearch = document.getElementById("file-search");
  const fileCompleteness = document.getElementById("file-completeness");
  const buttons = [];
  const sections = [];
  let selectedIndex = 0;
  let fileFilterQuery = "";
  let treeExpandAll = true;
  const expandedTreePaths = new Set();

"#,
    );
    html.push_str(&format!(
        "  let activeSourceId = {};\n  const reviewMutable = () => {} && activeSourceId === \"\";\n",
        escape_json_for_html(&active_source),
        if read_only { "false" } else { "true" },
    ));
    if live {
        html.push_str(&format!("  const initialLiveRevision = {revision};\n"));
        html.push_str(
            r#"  const actionStatus = document.getElementById("action-status");
            const threadPanel = document.getElementById("review-threads");
            let actionPending = false;
            let livePending = false;
            let liveEnabled = reviewMutable();
            try {
              liveEnabled = sessionStorage.getItem("sd-review-live") !== "off";
            } catch (error) {
              actionStatus.textContent = "Live preference unavailable: " + String(error);
            }
            if (!reviewMutable()) liveEnabled = false;
            let allThreads = [];
            let seenThreadRevision = -1;

            function rememberSelection(file) {
              location.hash = new URLSearchParams({ file: file.path, cl: file.cl }).toString();
            }

            function addNoteButton(parent, label, makeNote) {
              const button = document.createElement("button");
              button.type = "button";
              button.textContent = label;
              button.addEventListener("click", () => {
                const note = makeNote();
                if (note) void postNote(note);
              });
              parent.appendChild(button);
            }

            function showThreads() {
              threadPanel.replaceChildren();
              const heading = document.createElement("h2");
              heading.textContent = "Review threads";
              threadPanel.appendChild(heading);
              const selected = files[selectedIndex];
              for (const thread of allThreads) {
                if (thread.anchor?.file && thread.anchor.file !== selected?.path) continue;
                const card = document.createElement("div");
                card.className = "review-thread";
                const title = document.createElement("strong");
                title.textContent = thread.status + " · " + (thread.anchor?.file || "General note");
                card.appendChild(title);
                for (const message of thread.messages) {
                  const text = document.createElement("p");
                  text.textContent = message.actor + ": " + message.body;
                  card.appendChild(text);
                }
                if (thread.status === "active") {
                  addNoteButton(card, "Reply", () => {
                    const body = prompt("Reply to review thread");
                    return body === null ? null : { action: "note", taskId: thread.taskId, body };
                  });
                  addNoteButton(card, "Resolve", () => ({
                    action: "resolve", taskId: thread.taskId,
                  }));
                  addNoteButton(card, "Abandon", () => ({
                    action: "abandon", taskId: thread.taskId,
                  }));
                }
                threadPanel.appendChild(card);
              }
            }

            async function refreshThreads() {
              try {
                const response = await fetch("/threads" + location.search);
                const result = await response.json();
                if (!response.ok || result.ok !== true) {
                  throw new Error(result.error || "Review threads failed (HTTP " + response.status + ")");
                }
                allThreads = result.data.threads;
                seenThreadRevision = result.data.threadRev;
                showThreads();
              } catch (error) {
                actionStatus.textContent = error instanceof Error ? error.message : String(error);
              }
            }

            async function postNote(note) {
              if (actionPending) return;
              actionPending = true;
              try {
                const response = await fetch("/note" + location.search, {
                  method: "POST",
                  headers: { "Content-Type": "application/json" },
                  body: JSON.stringify(note),
                });
                const result = await response.json();
                if (!response.ok || result.ok !== true) {
                  throw new Error(result.error || "Review note failed (HTTP " + response.status + ")");
                }
                actionStatus.textContent = "Review thread updated";
                await refreshThreads();
              } catch (error) {
                actionStatus.textContent = error instanceof Error ? error.message : String(error);
              } finally {
                actionPending = false;
              }
            }

            async function toggleBlame(file, section) {
              const existing = section.querySelector(".review-blame");
              if (existing) {
                existing.remove();
                return;
              }
              try {
                const query = new URLSearchParams(location.search);
                query.set("path", file.path);
                query.set("cl", file.cl);
                query.set("side", "target");
                const response = await fetch("/blame?" + query.toString());
                const result = await response.json();
                if (!response.ok || result.ok !== true) {
                  throw new Error(result.error || "Blame failed (HTTP " + response.status + ")");
                }
                const details = document.createElement("pre");
                details.className = "review-blame";
                details.textContent = result.data.map(entry =>
                  entry.line + " " + entry.author + " " + entry.sha + " " + entry.summary
                ).join("\n");
                section.appendChild(details);
              } catch (error) {
                actionStatus.textContent = error instanceof Error ? error.message : String(error);
              }
            }

            async function postAction(action) {
    if (actionPending) return;
    actionPending = true;
    actionStatus.textContent = "Applying " + action.action + "…";
    try {
      const actionQuery = new URLSearchParams(location.search);
      if (activeSourceId) actionQuery.set("source", activeSourceId);
      const response = await fetch("/action?" + actionQuery.toString(), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(action),
      });
      const result = await response.json();
      if (!response.ok || result.ok !== true) {
        throw new Error(result.error || "Review action failed (HTTP " + response.status + ")");
      }
      const selected = files[selectedIndex];
      if (selected) rememberSelection(selected);
      location.reload();
    } catch (error) {
      actionStatus.textContent = error instanceof Error ? error.message : String(error);
    } finally {
      actionPending = false;
    }
  }

  function addAction(parent, label, makeAction, warning) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = label;
    button.addEventListener("click", () => {
      if (warning && !confirm(warning)) return;
      const action = makeAction();
      if (action) void postAction(action);
    });
    parent.appendChild(button);
  }

"#,
        );
    }
    html.push_str(
        r#"  function fileKey(file) {
    return String(file.cl || "default") + "\n" + String(file.path || "");
  }

  function normalizeTreePath(path) {
    return String(path || "").split("\\").join("/").replace(/^\/+/, "");
  }

  function fileNameFromPath(path) {
    const normalized = normalizeTreePath(path);
    const separator = normalized.lastIndexOf("/");
    return separator >= 0 ? normalized.slice(separator + 1) : normalized;
  }

  function filePathContext(path) {
    const normalized = normalizeTreePath(path);
    const separator = normalized.lastIndexOf("/");
    return separator > 0 ? normalized.slice(0, separator) : "";
  }

  function normalizeFileQuery(query) {
    return String(query || "").trim().toLowerCase();
  }

  function fileMatchesQuery(file, query) {
    const needle = normalizeFileQuery(query);
    if (!needle) return true;
    return [
      file.path,
      fileNameFromPath(file.path),
      filePathContext(file.path),
      file.cl,
      file.action,
      fileKey(file),
    ].some(value => String(value || "").toLowerCase().includes(needle));
  }

  function buildPathTree(sourceFiles) {
    const createDirectory = (name, path) => ({
      kind: "dir", name, path, directories: new Map(), files: [], fileCount: 0,
    });
    const root = createDirectory("", "");
    sourceFiles.forEach((file, fileIndex) => {
      const normalized = normalizeTreePath(file.path);
      const segments = normalized.split("/").filter(Boolean);
      if (!segments.length) return;
      let cursor = root;
      segments.slice(0, -1).forEach(segment => {
        if (!cursor.directories.has(segment)) {
          const path = cursor.path ? cursor.path + "/" + segment : segment;
          cursor.directories.set(segment, createDirectory(segment, path));
        }
        cursor = cursor.directories.get(segment);
      });
      cursor.files.push({
        kind: "file",
        name: segments[segments.length - 1],
        path: normalized,
        file,
        fileIndex,
        fileCount: 1,
      });
    });
    const freezeDirectory = directory => {
      const children = [
        ...Array.from(directory.directories.values(), freezeDirectory),
        ...directory.files,
      ].sort((left, right) => {
        const byName = left.name.localeCompare(right.name);
        if (byName !== 0) return byName;
        if (left.kind !== right.kind) return left.kind === "dir" ? -1 : 1;
        if (left.kind === "file" && right.kind === "file") {
          return String(left.file.cl || "default").localeCompare(String(right.file.cl || "default"));
        }
        return 0;
      });
      return {
        kind: "dir",
        name: directory.name,
        path: directory.path,
        children,
        fileCount: children.reduce((total, child) => total + child.fileCount, 0),
      };
    };
    return freezeDirectory(root);
  }

  function filterPathTree(root, query) {
    if (!normalizeFileQuery(query)) return root;
    const filterNode = node => {
      if (node.kind === "file") return fileMatchesQuery(node.file, query) ? node : null;
      const children = node.children.map(filterNode).filter(Boolean);
      if (!children.length) return null;
      return {
        kind: "dir",
        name: node.name,
        path: node.path,
        children,
        fileCount: children.reduce((total, child) => total + child.fileCount, 0),
      };
    };
    return filterNode(root) || {
      kind: "dir", name: root.name, path: root.path, children: [], fileCount: 0,
    };
  }

  function seedExpandedTreePaths(root) {
    if (!treeExpandAll) return;
    const visit = node => {
      if (node.kind !== "dir") return;
      expandedTreePaths.add(node.path);
      node.children.forEach(visit);
    };
    visit(root);
  }

  function flattenPathTree(root) {
    const rows = [];
    const visit = (node, depth) => {
      if (node.kind === "file") {
        rows.push({ kind: "file", depth, node });
        return;
      }
      const expanded = treeExpandAll || expandedTreePaths.has(node.path);
      rows.push({ kind: "dir", depth, node, expanded });
      if (expanded) node.children.forEach(child => visit(child, depth + 1));
    };
    root.children.forEach(child => visit(child, 0));
    return rows;
  }

  function navigationIndexes() {
    const indexes = [];
    files.forEach((file, index) => {
      if (fileMatchesQuery(file, fileFilterQuery)) indexes.push(index);
    });
    return indexes;
  }

  function formatFileCompleteness(positionIndex, total) {
    if (!total) return "0 of 0 changed files";
    const safePosition = Math.min(total, Math.max(1, Math.floor(positionIndex || 1)));
    return String(safePosition) + " of " + String(total) + " changed files";
  }

  function currentSelectionKey() {
    return files[selectedIndex] ? fileKey(files[selectedIndex]) : "";
  }

  function setActiveFile(index) {
    if (!files.length) {
      stream.hidden = true;
      empty.hidden = false;
      position.textContent = "0 / 0";
      fileCompleteness.textContent = "0 of 0 changed files";
      previous.disabled = true;
      next.disabled = true;
      return;
    }
    stream.hidden = false;
    empty.hidden = true;
    selectedIndex = index;
    const navigable = navigationIndexes();
    const visiblePosition = navigable.indexOf(selectedIndex);
    const completenessPosition = visiblePosition >= 0 ? visiblePosition + 1 : (navigable.length ? 1 : 0);
    let completeness = formatFileCompleteness(completenessPosition, files.length);
    if (normalizeFileQuery(fileFilterQuery) && navigable.length !== files.length) {
      completeness += " · showing " + String(navigable.length);
    }
    position.textContent = completeness;
    fileCompleteness.textContent = completeness;
    previous.disabled = navigable.length < 2;
    next.disabled = navigable.length < 2;
    buttons.forEach((button, buttonIndex) => {
      button.setAttribute("aria-current", buttonIndex === selectedIndex ? "true" : "false");
    });
    sections.forEach((section, sectionIndex) => {
      section.classList.toggle("active-file", sectionIndex === selectedIndex);
    });
"#,
    );
    if live {
        html.push_str("    showThreads();\n");
    }
    html.push_str(
        r#"  }

  function scrollToFile(index) {
    setActiveFile(index);
"#,
    );
    if live {
        html.push_str(
            r#"    if (files[index]) {
      rememberSelection(files[index]);
    }
"#,
        );
    }
    html.push_str(
        r#"    const section = sections[index];
    if (section) {
      section.scrollIntoView({ block: "start", behavior: "smooth" });
    }
  }

  function renderFileTree() {
    list.replaceChildren();
    buttons.length = 0;
    const root = buildPathTree(files);
    seedExpandedTreePaths(root);
    const filtered = filterPathTree(root, fileFilterQuery);
    flattenPathTree(filtered).forEach(row => {
      const item = document.createElement("li");
      if (row.kind === "dir") {
        const directory = document.createElement("button");
        directory.type = "button";
        directory.className = "path-dir-button";
        directory.style.paddingLeft = String(9 + row.depth * 14) + "px";
        directory.setAttribute("data-tree-path", row.node.path);
        directory.setAttribute("data-file-count", String(row.node.fileCount));
        directory.setAttribute("aria-expanded", row.expanded ? "true" : "false");
        const twist = document.createElement("span");
        twist.className = "path-dir-twist";
        twist.textContent = row.expanded ? "v" : ">";
        const directoryName = document.createElement("span");
        directoryName.className = "path-dir-name";
        directoryName.textContent = row.node.name || "/";
        const directoryCount = document.createElement("span");
        directoryCount.className = "path-dir-count";
        directoryCount.textContent = String(row.node.fileCount) +
          (row.node.fileCount === 1 ? " file" : " files");
        directory.appendChild(twist);
        directory.appendChild(directoryName);
        directory.appendChild(directoryCount);
        directory.addEventListener("click", event => {
          event.preventDefault();
          treeExpandAll = false;
          if (expandedTreePaths.has(row.node.path)) {
            expandedTreePaths.delete(row.node.path);
          } else {
            expandedTreePaths.add(row.node.path);
          }
          renderFileTree();
        });
        item.appendChild(directory);
        list.appendChild(item);
        return;
      }
      const file = row.node.file;
      const button = document.createElement("button");
      button.type = "button";
      button.className = "file-button";
      button.style.paddingLeft = String(13 + row.depth * 14) + "px";
      button.title = file.action + ": " + file.path + " [" + file.cl + "]";
      button.setAttribute("data-file-key", fileKey(file));
      button.setAttribute("data-file-path", file.path);
      button.setAttribute("data-file-cl", file.cl);
      button.setAttribute("aria-controls", "review-file-" + String(row.node.fileIndex));
      const fileName = document.createElement("span");
      fileName.className = "file-name";
      fileName.textContent = row.node.name;
      button.appendChild(fileName);
      if (file.cl !== "default") {
        const fileCl = document.createElement("span");
        fileCl.className = "file-cl";
        fileCl.textContent = file.cl;
        button.appendChild(fileCl);
      }
      button.addEventListener("click", () => scrollToFile(row.node.fileIndex));
      item.appendChild(button);
      list.appendChild(item);
      buttons[row.node.fileIndex] = button;
    });
    setActiveFile(selectedIndex);
  }

  function renderFiles(preferredKey) {
    const exactIndex = preferredKey
      ? files.findIndex(file => fileKey(file) === preferredKey)
      : -1;
    stream.replaceChildren();
    sections.length = 0;
    selectedIndex = exactIndex >= 0 ? exactIndex : 0;
    files.forEach((file, index) => {
    const section = document.createElement("section");
    section.className = "review-stream-file-section";
    section.id = "review-file-" + String(index);
    section.setAttribute("data-file-index", String(index));
    const sectionHeader = document.createElement("header");
    sectionHeader.className = "review-stream-file-header";
    const sectionPath = document.createElement("h2");
    sectionPath.className = "review-stream-file-path";
    sectionPath.textContent = file.path;
    const sectionMeta = document.createElement("span");
    sectionMeta.className = "review-stream-file-meta";
    sectionMeta.textContent = file.action + " · " + file.cl;
    sectionHeader.appendChild(sectionPath);
    sectionHeader.appendChild(sectionMeta);
    section.appendChild(sectionHeader);
"#,
    );
    if live {
        html.push_str(
            r#"    const actions = document.createElement("div");
    actions.className = "review-actions";
"#,
        );
        if !read_only {
            html.push_str(
                r#"    if (reviewMutable()) {
      if (!file.merge) {
      addAction(actions, "Assign file", () => {
        const cl = prompt("Target changelist", file.cl);
        if (cl === null) return null;
        return { action: "assign", cl: cl.trim(), files: [file.path] };
      });
      addAction(actions, "Assign line", () => {
        const cl = prompt("Target changelist", file.cl);
        if (cl === null) return null;
        const input = prompt("Worktree line number to assign");
        if (input === null) return null;
        const line = Number(input);
        if (!/^[1-9]\d*$/.test(input) || !Number.isSafeInteger(line)) {
          actionStatus.textContent = "Enter a positive worktree line number.";
          return null;
        }
        return { action: "chunk", cl: cl.trim(), file: file.path, line };
      });
      addAction(actions, "Revert file", () => ({ action: "revert", files: [file.path] }),
        "Discard worktree changes in " + file.path + "?");
      addAction(actions, "Revert changelist", () => ({ action: "revertCl", cl: file.cl }),
        "Discard all changes in changelist " + file.cl + "?");
      addAction(actions, "Submit changelist", () => ({ action: "submitCl", cl: file.cl }),
        "Submit all changes in changelist " + file.cl + "?");
      const blame = document.createElement("button");
      blame.type = "button";
      blame.textContent = "Blame";
      blame.addEventListener("click", () => { void toggleBlame(file, section); });
      actions.appendChild(blame);
      } else {
        for (const [ref, label] of [["current", "Take current file"], ["incoming", "Take incoming file"], ["base", "Take base file"]]) {
          addAction(actions, label, () => ({ action: "resolveTakeRef", path: file.path, ref }),
            "Replace the whole result for " + file.path + " with " + ref + "?");
        }
      }
    }
"#,
            );
        }
        html.push_str(
            r#"    addNoteButton(actions, "Add note", () => {
      const body = prompt("Review note for " + file.path);
      if (body === null) return null;
      const lineInput = prompt("Worktree line number (optional)", "");
      if (lineInput === null) return null;
      if (lineInput && (!/^[1-9]\d*$/.test(lineInput) || !Number.isSafeInteger(Number(lineInput)))) {
        actionStatus.textContent = "Enter a positive worktree line number.";
        return null;
      }
      return { action: "note", body, file: file.path, ...(lineInput ? { line: Number(lineInput) } : {}) };
    });
    section.appendChild(actions);
"#,
        );
    }
    html.push_str(
        r#"    if (file.merge) {
      const merge = document.createElement("div");
      merge.className = "review-stream-merge";
      file.merge.chunks.forEach((chunk, chunkIndex) => {
        const card = document.createElement("div");
        card.className = "review-stream-merge-chunk";
        const status = document.createElement("strong");
        status.textContent = "Chunk " + String(chunkIndex + 1) + ": " + chunk.status +
          (chunk.accepted ? " (" + chunk.accepted + ")" : "");
        card.appendChild(status);
        const sides = document.createElement("div");
        sides.className = "review-stream-merge-sides";
        [["base", "Base"], ["current", file.merge.currentName], ["other", file.merge.otherName]]
          .forEach(([name, label]) => {
            const pane = document.createElement("div");
            const heading = document.createElement("strong");
            heading.textContent = label;
            const side = document.createElement("pre");
            side.textContent = chunk[name] == null ? "(absent)" : chunk[name];
            pane.appendChild(heading);
            pane.appendChild(side);
            sides.appendChild(pane);
          });
        card.appendChild(sides);
"#,
    );
    if live && !read_only {
        html.push_str(
            r#"        if (reviewMutable() && chunk.status === "unresolved") {
          const chunkActions = document.createElement("div");
          chunkActions.className = "review-actions";
          for (const [ref, label] of [["current", "Take current"], ["incoming", "Take incoming"], ["base", "Take base"]]) {
            addAction(chunkActions, label, () => ({
              action: "resolveTakeChunk", path: file.path, chunk: chunk.chunk, ref,
            }));
          }
          card.appendChild(chunkActions);
        }
"#,
        );
    }
    html.push_str(
        r#"        merge.appendChild(card);
      });
      const resultHeading = document.createElement("strong");
      resultHeading.textContent = "Result (current worktree projection)";
      const result = document.createElement("pre");
      result.className = "review-stream-merge-result";
      result.textContent = file.merge.result == null ? "(file deleted by current decisions)" : file.merge.result;
      merge.appendChild(resultHeading);
      merge.appendChild(result);
      section.appendChild(merge);
    } else {
      const sectionDiff = document.createElement("pre");
      sectionDiff.className = "review-stream-file-diff";
      sectionDiff.tabIndex = 0;
      sectionDiff.textContent = file.diff;
      section.appendChild(sectionDiff);
    }
    stream.appendChild(section);
    sections.push(section);
    });
    renderFileTree();
  }

  function stepFileSelection(delta) {
    const navigable = navigationIndexes();
    if (!navigable.length) return;
    const current = navigable.indexOf(selectedIndex);
    const nextPosition = current < 0
      ? (delta < 0 ? navigable.length - 1 : 0)
      : (current + delta + navigable.length) % navigable.length;
    scrollToFile(navigable[nextPosition]);
  }

  previous.addEventListener("click", () => {
    stepFileSelection(-1);
  });
  next.addEventListener("click", () => {
    stepFileSelection(1);
  });
  fileSearch.addEventListener("input", () => {
    fileFilterQuery = String(fileSearch.value || "");
    renderFileTree();
  });
  document.addEventListener("keydown", (event) => {
    const target = event.target;
    const tagName = target && target.tagName ? target.tagName.toLowerCase() : "";
    if (tagName === "input" || tagName === "textarea" || (target && target.isContentEditable)) {
      return;
    }
    if ((event.key === "j" || event.key === "J" || event.key === "ArrowDown") && files.length) {
      stepFileSelection(1);
      event.preventDefault();
    } else if ((event.key === "k" || event.key === "K" || event.key === "ArrowUp") && files.length) {
      stepFileSelection(-1);
      event.preventDefault();
    }
  });

"#,
    );
    if live {
        html.push_str(
            "  document.getElementById(\"refresh-review\").addEventListener(\"click\", () => location.reload());\n",
        );
        html.push_str(
            r#"  const savedSelection = new URLSearchParams(location.hash.slice(1));
  const savedFile = savedSelection.get("file");
  const savedCl = savedSelection.get("cl");
  const exactIndex = files.findIndex(file => file.path === savedFile && file.cl === savedCl);
  const savedIndex = exactIndex >= 0 ? exactIndex : files.findIndex(file => file.path === savedFile);
  async function checkLive() {
              if (livePending) return;
              livePending = true;
              try {
      const response = await fetch("/live" + location.search);
      const state = await response.json();
      if (!response.ok || state.ok !== true) {
        throw new Error(state.error || "Live review failed (HTTP " + response.status + ")");
      }
      const pending = state.pendingNavigate;
      if (pending) {
        const index = files.findIndex(file => file.path === pending.target.file);
        const status = index >= 0 ? "applied" : "failed";
        if (index >= 0) {
          scrollToFile(index);
        }
        const ack = await fetch("/navigate" + location.search, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            ack: true, id: pending.id, status,
            ...(status === "failed" ? { error: "file not in review: " + pending.target.file } : {}),
          }),
        });
        const result = await ack.json();
        if (!ack.ok || result.ok !== true) {
          throw new Error(result.error || "Navigation acknowledgement failed (HTTP " + ack.status + ")");
        }
      }
      if (state.threadRev !== seenThreadRevision) {
        await refreshThreads();
      }
      if (liveEnabled && !activeSourceId && state.liveRevision > initialLiveRevision && !actionPending) {
        const selected = files[selectedIndex];
        if (selected) rememberSelection(selected);
        location.reload();
      }
    } catch (error) {
      actionStatus.textContent = error instanceof Error ? error.message : String(error);
    } finally {
      livePending = false;
    }
  }
  // The TypeScript live review measured a 1000 ms probe as cheap; reload only after revision changes.
  setInterval(() => { void checkLive(); }, 1000);
  void refreshThreads();
"#,
        );
        html.push_str(
            r#"  const toggleLive = document.getElementById("toggle-live-review");
  const updateLiveLabel = () => { toggleLive.textContent = liveEnabled ? "Live on" : "Live off"; };
  updateLiveLabel();
  toggleLive.addEventListener("click", () => {
    if (activeSourceId) {
      liveEnabled = false;
      updateLiveLabel();
      return;
    }
    liveEnabled = !liveEnabled;
    try {
      sessionStorage.setItem("sd-review-live", liveEnabled ? "on" : "off");
    } catch (error) {
      actionStatus.textContent = "Live preference unavailable: " + String(error);
    }
    updateLiveLabel();
    if (liveEnabled) void checkLive();
  });
"#,
        );
    }
    if history_mode {
        html.push_str(
            r##"  let historySources = [];
  function filesFromSourceRecords(records) {
    return records
      .filter(record => record && record.kind === "file")
      .map(record => ({
        path: String(record.path || ""),
        action: String(record.action || "edit"),
        cl: String(record.cl || "default"),
        diff: String(record.diff || record.newContent || ""),
      }));
  }
  function setSourceData(records, id) {
    const selectedKey = currentSelectionKey();
    files = filesFromSourceRecords(records);
    activeSourceId = String(id || "");
    const meta = records.find(record => record && record.kind === "meta") || {};
    const sourceId = String(meta.sourceId || activeSourceId);
    document.getElementById("review-source").textContent =
      sourceId ? "Commit " + sourceId.slice(0, 10) : "Working tree";
    liveEnabled = false;
    updateLiveLabel();
    renderFiles(selectedKey);
    renderHistorySources(historySources);
  }
  function renderHistorySources(sources) {
    const historyList = document.getElementById("history-list");
    historyList.replaceChildren();
    if (!sources.length) {
      const emptyHistory = document.createElement("div");
      emptyHistory.className = "history-empty";
      emptyHistory.textContent = "No submitted history";
      historyList.appendChild(emptyHistory);
      return;
    }
    sources.forEach((source, index) => {
      const id = String(source.id || "");
      const button = document.createElement("button");
      button.type = "button";
      button.className = "history-source";
      button.setAttribute("aria-current", id === activeSourceId ? "true" : "false");
      const label = document.createElement("strong");
      label.textContent = "#" + String(index) + "  " + String(source.label || id);
      const details = document.createElement("span");
      details.textContent = [id.slice(0, 10), source.date || "", source.user || ""]
        .filter(Boolean)
        .join("  ");
      button.appendChild(label);
      button.appendChild(details);
      button.addEventListener("click", async () => {
        if (!id || id === activeSourceId) return;
        button.disabled = true;
        try {
          const query = new URLSearchParams(location.search);
          query.set("id", id);
          const response = await fetch("/source?" + query.toString(), { cache: "no-store" });
          const result = await response.json();
          if (!response.ok || result.ok !== true) {
            throw new Error(result.error || "Source selection failed (HTTP " + response.status + ")");
          }
          setSourceData(Array.isArray(result.data) ? result.data : [], id);
        } catch (error) {
          actionStatus.textContent = error instanceof Error ? error.message : String(error);
          button.disabled = false;
        }
      });
      historyList.appendChild(button);
    });
  }
  async function loadHistorySources() {
    try {
      const response = await fetch("/sources" + location.search, { cache: "no-store" });
      const result = await response.json();
      if (!response.ok || result.ok !== true || !Array.isArray(result.data)) {
        throw new Error(result.error || "History sources failed (HTTP " + response.status + ")");
      }
      historySources = result.data;
      renderHistorySources(historySources);
    } catch (error) {
      const historyList = document.getElementById("history-list");
      historyList.innerHTML = '<div class="history-empty">History unavailable</div>';
      actionStatus.textContent = error instanceof Error ? error.message : String(error);
    }
  }
  void loadHistorySources();
"##,
        );
    }
    html.push_str("  renderFiles();\n");
    if live {
        html.push_str("  if (savedIndex >= 0) scrollToFile(savedIndex);\n");
    }
    html.push_str(
        r#"})();
</script>
</body>
</html>
"#,
    );
    Ok(html)
}

fn collect_files(records: &[Value]) -> Result<Vec<ReviewFile>, ReviewHtmlError> {
    let mut files = Vec::new();
    let mut chunks = Vec::new();
    for (index, record) in records.iter().enumerate() {
        let object = record.as_object().ok_or_else(|| {
            ReviewHtmlError::Invalid(format!(
                "soda: review HTML record {index} must be an object."
            ))
        })?;
        let kind = required_string(object, index, "kind", "record")?;
        match kind {
            "meta" => validate_optional_string(object, index, "head", "meta")?,
            "file" => {
                let path = required_string(object, index, "path", "file")?;
                if path.trim().is_empty() {
                    return Err(ReviewHtmlError::Invalid(format!(
                        "soda: review HTML file record {index} requires non-empty field 'path'."
                    )));
                }
                let diff = match optional_string(object, index, "diff", "file")? {
                    Some(diff) if !diff.is_empty() => diff.to_owned(),
                    supplied => {
                        let old = optional_string(object, index, "oldContent", "file")?;
                        let new = optional_string(object, index, "newContent", "file")?;
                        if old.is_none() && new.is_none() {
                            supplied
                                .map(str::to_owned)
                                .ok_or_else(|| {
                                    ReviewHtmlError::Invalid(format!(
                                        "soda: review HTML file record {index} requires string field 'diff'."
                                    ))
                                })?
                        } else {
                            crate::review_records::full_context_unified_diff(
                                old.unwrap_or(""),
                                new.unwrap_or(""),
                            )
                        }
                    }
                };
                let action = optional_string(object, index, "action", "file")?.unwrap_or("edit");
                let cl = optional_string(object, index, "cl", "file")?.unwrap_or("default");
                files.push(ReviewFile {
                    path: path.to_owned(),
                    action: action.to_owned(),
                    cl: cl.to_owned(),
                    diff,
                    merge: None,
                });
            }
            "chunk" => validate_chunk(object, index)?,
            "merge" => {
                let path = required_string(object, index, "path", "merge")?;
                if path.trim().is_empty() {
                    return Err(ReviewHtmlError::Invalid(format!(
                        "soda: review HTML merge record {index} requires non-empty field 'path'."
                    )));
                }
                let current_name = optional_string(object, index, "currentName", "merge")?
                    .or(optional_string(object, index, "currentRef", "merge")?)
                    .unwrap_or("current");
                let other_name = optional_string(object, index, "otherName", "merge")?
                    .or(optional_string(object, index, "otherRef", "merge")?)
                    .unwrap_or("other");
                let result = optional_nullable_string(object, index, "result", "merge")?;
                files.push(ReviewFile {
                    path: path.to_owned(),
                    action: "merge".to_owned(),
                    cl: "conflict".to_owned(),
                    diff: String::new(),
                    merge: Some(ReviewMerge {
                        current_name: current_name.to_owned(),
                        other_name: other_name.to_owned(),
                        result: result.map(str::to_owned),
                        chunks: Vec::new(),
                    }),
                });
            }
            "mergeChunk" => {
                let path = required_string(object, index, "path", "mergeChunk")?;
                let chunk = required_string(object, index, "chunk", "mergeChunk")?;
                let ordinal = object.get("ordinal").and_then(Value::as_u64).ok_or_else(|| {
                    ReviewHtmlError::Invalid(format!(
                        "soda: review HTML mergeChunk record {index} requires non-negative integer field 'ordinal'."
                    ))
                })?;
                let status = required_string(object, index, "status", "mergeChunk")?;
                if status != "resolved" && status != "unresolved" {
                    return Err(ReviewHtmlError::Invalid(format!(
                        "soda: review HTML mergeChunk record {index} has unsupported status '{status}'."
                    )));
                }
                chunks.push((
                    index,
                    path.to_owned(),
                    ReviewMergeChunk {
                        chunk: chunk.to_owned(),
                        ordinal,
                        status: status.to_owned(),
                        accepted: optional_nullable_string(
                            object,
                            index,
                            "accepted",
                            "mergeChunk",
                        )?
                        .map(str::to_owned),
                        base: optional_nullable_string(object, index, "base", "mergeChunk")?
                            .map(str::to_owned),
                        current: optional_nullable_string(object, index, "current", "mergeChunk")?
                            .map(str::to_owned),
                        other: optional_nullable_string(object, index, "other", "mergeChunk")?
                            .map(str::to_owned),
                    },
                ));
            }
            _ => {
                return Err(ReviewHtmlError::Invalid(format!(
                    "soda: review HTML record {index} has unsupported kind '{kind}'."
                )));
            }
        }
    }
    for (index, path, chunk) in chunks {
        let merge = files
            .iter_mut()
            .filter_map(|file| {
                if file.path == path {
                    file.merge.as_mut()
                } else {
                    None
                }
            })
            .next()
            .ok_or_else(|| {
                ReviewHtmlError::Invalid(format!(
                    "soda: review HTML mergeChunk record {index} has no matching merge record for '{path}'."
                ))
            })?;
        merge.chunks.push(chunk);
    }
    for file in &mut files {
        if let Some(merge) = &mut file.merge {
            merge.chunks.sort_by_key(|chunk| chunk.ordinal);
        }
    }
    files.sort_by(|left, right| {
        normalized_path(&left.path)
            .cmp(&normalized_path(&right.path))
            .then_with(|| left.cl.cmp(&right.cl))
    });
    Ok(files)
}

fn normalized_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn validate_chunk(record: &Map<String, Value>, index: usize) -> Result<(), ReviewHtmlError> {
    for key in ["path", "cl"] {
        required_string(record, index, key, "chunk")?;
    }
    for key in [
        "index",
        "worktreeStart",
        "worktreeLines",
        "headStart",
        "headLines",
    ] {
        if record.get(key).and_then(Value::as_u64).is_none() {
            return Err(ReviewHtmlError::Invalid(format!(
                "soda: review HTML chunk record {index} requires non-negative integer field '{key}'."
            )));
        }
    }
    Ok(())
}

fn required_string<'a>(
    record: &'a Map<String, Value>,
    index: usize,
    key: &str,
    record_name: &str,
) -> Result<&'a str, ReviewHtmlError> {
    record.get(key).and_then(Value::as_str).ok_or_else(|| {
        ReviewHtmlError::Invalid(format!(
            "soda: review HTML {record_name} record {index} requires string field '{key}'."
        ))
    })
}

fn optional_string<'a>(
    record: &'a Map<String, Value>,
    index: usize,
    key: &str,
    record_name: &str,
) -> Result<Option<&'a str>, ReviewHtmlError> {
    match record.get(key) {
        None => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(ReviewHtmlError::Invalid(format!(
            "soda: review HTML {record_name} record {index} field '{key}' must be a string."
        ))),
    }
}

fn optional_nullable_string<'a>(
    record: &'a Map<String, Value>,
    index: usize,
    key: &str,
    record_name: &str,
) -> Result<Option<&'a str>, ReviewHtmlError> {
    match record.get(key) {
        None | Some(Value::Null) => Ok(None),
        _ => optional_string(record, index, key, record_name),
    }
}

fn validate_optional_string(
    record: &Map<String, Value>,
    index: usize,
    key: &str,
    record_name: &str,
) -> Result<(), ReviewHtmlError> {
    optional_string(record, index, key, record_name).map(|_| ())
}

fn escape_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

fn escape_json_for_html(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '<' => escaped.push_str("\\u003c"),
            '>' => escaped.push_str("\\u003e"),
            '&' => escaped.push_str("\\u0026"),
            '\u{2028}' => escaped.push_str("\\u2028"),
            '\u{2029}' => escaped.push_str("\\u2029"),
            _ => escaped.push(character),
        }
    }
    escaped
}
