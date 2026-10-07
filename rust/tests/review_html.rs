use boa_engine::{Context, Source};
use serde_json::json;
use soda_rs::review_html::{
    render_live_history_review_html_at_revision, render_live_review_html,
    render_live_review_html_at_revision, render_review_html,
};

fn run_generated_browser_script(html: &str, assertions: &str) {
    let data_start = html
        .find(r#"<script type="application/json" id="sd-review-data">"#)
        .expect("review data script should exist")
        + r#"<script type="application/json" id="sd-review-data">"#.len();
    let data_end = html[data_start..]
        .find("</script>")
        .map(|offset| data_start + offset)
        .expect("review data script should close");
    let data = serde_json::to_string(&html[data_start..data_end])
        .expect("review data should serialize for the browser harness");
    let script_start = html
        .rfind("<script>\n")
        .expect("review browser script should exist")
        + "<script>\n".len();
    let script_end = html[script_start..]
        .find("</script>")
        .map(|offset| script_start + offset)
        .expect("review browser script should close");
    let script = &html[script_start..script_end];
    let program = format!(
        r#"
const global = globalThis;
function failure(actual, expected, message) {{
  throw new Error("browser assertion failed: " + (message || "") +
    " actual=" + JSON.stringify(actual) + " expected=" + JSON.stringify(expected));
}}
function same(actual, expected) {{
  if (Object.is(actual, expected)) return true;
  if (actual === null || expected === null ||
      typeof actual !== "object" || typeof expected !== "object") return false;
  if (Object.getPrototypeOf(actual) !== Object.getPrototypeOf(expected)) return false;
  const keys = Reflect.ownKeys(actual);
  const expectedKeys = Reflect.ownKeys(expected);
  return keys.length === expectedKeys.length &&
    keys.every(key => Object.hasOwn(expected, key) && same(actual[key], expected[key]));
}}
const assert = {{
  equal(actual, expected, message) {{
    if (!Object.is(actual, expected)) failure(actual, expected, message);
  }},
  notEqual(actual, expected, message) {{
    if (Object.is(actual, expected)) failure(actual, expected, message);
  }},
  ok(actual, message) {{
    if (!actual) failure(actual, true, message);
  }},
  deepEqual(actual, expected, message) {{
    if (!same(actual, expected)) failure(actual, expected, message);
  }},
}};

class ClassList {{
  constructor(element) {{ this.element = element; }}
  names() {{ return this.element.className.split(/\s+/).filter(Boolean); }}
  contains(name) {{ return this.names().includes(name); }}
  add(name) {{
    if (!this.contains(name)) this.element.className = this.names().concat(name).join(" ");
  }}
  remove(name) {{
    this.element.className = this.names().filter(value => value !== name).join(" ");
  }}
  toggle(name, force) {{
    const enabled = force === undefined ? !this.contains(name) : Boolean(force);
    if (enabled) this.add(name); else this.remove(name);
    return enabled;
  }}
}}

class Element {{
  constructor(tagName) {{
    this.tagName = String(tagName).toUpperCase();
    this.children = [];
    this.attributes = new Map();
    this.listeners = new Map();
    this.className = "";
    this.classList = new ClassList(this);
    this.style = {{}};
    this.textContent = "";
    this.hidden = false;
    this.disabled = false;
    this.value = "";
  }}
  appendChild(child) {{ this.children.push(child); return child; }}
  replaceChildren(...children) {{ this.children = children; }}
  setAttribute(name, value) {{ this.attributes.set(name, String(value)); }}
  getAttribute(name) {{ return this.attributes.has(name) ? this.attributes.get(name) : null; }}
  addEventListener(type, listener) {{
    const listeners = this.listeners.get(type) || [];
    listeners.push(listener);
    this.listeners.set(type, listeners);
  }}
  dispatch(type, event = {{}}) {{
    for (const listener of this.listeners.get(type) || []) listener(event);
  }}
  scrollIntoView() {{ this.scrolled = true; }}
}}

const elements = new Map();
function register(id) {{
  const element = new Element("div");
  elements.set(id, element);
  return element;
}}
const documentListeners = new Map();
global.document = {{
  createElement: tagName => new Element(tagName),
  getElementById: id => elements.get(id) || null,
  addEventListener(type, listener) {{
    const listeners = documentListeners.get(type) || [];
    listeners.push(listener);
    documentListeners.set(type, listeners);
  }},
  dispatch(type, event = {{}}) {{
    for (const listener of documentListeners.get(type) || []) listener(event);
  }},
}};

register("sd-review-data").textContent = {data};
for (const id of [
  "file-list",
  "review-stream",
  "file-position",
  "empty",
  "previous-file",
  "next-file",
  "file-search",
  "file-completeness",
]) register(id);

{script}

{assertions}
"#
    );
    Context::default()
        .eval(Source::from_bytes(&program))
        .unwrap_or_else(|error| panic!("generated browser behavior failed: {error}"));
}

#[test]
fn native_browser_assertions_report_value_and_shape_mismatches() {
    let html = render_review_html(&[], "assertion fixture").expect("render assertion fixture");
    run_generated_browser_script(
        &html,
        r#"
function diagnostic(check) {
  try { check(); } catch (error) { return error.message; }
  throw new Error("mismatched browser assertion did not report an error");
}
assert.equal(diagnostic(() => assert.equal("actual", "expected")),
  'browser assertion failed:  actual="actual" expected="expected"');
assert.equal(diagnostic(() => assert.notEqual("same", "same")),
  'browser assertion failed:  actual="same" expected="same"');
assert.equal(diagnostic(() => assert.ok(false)),
  'browser assertion failed:  actual=false expected=true');
assert.equal(diagnostic(() => assert.deepEqual(["actual"], ["expected"])),
  'browser assertion failed:  actual=["actual"] expected=["expected"]');
"#,
    );
}

#[test]
fn live_html_renderer_uses_the_shared_stream_with_refresh_control() {
    let html = render_live_review_html(
        &[json!({"kind": "file", "path": "changed.txt", "action": "edit", "diff": "+now"})],
        "sd vdiff",
    )
    .expect("live records should render");
    assert!(html.contains("connect-src 'self'"));
    assert!(html.contains("id=\"refresh-review\""));
    assert!(html.contains("location.reload()"));
    assert!(html.contains("id=\"review-stream\""));
    assert!(html.contains(r#""path":"changed.txt""#));
}

#[test]
fn live_html_exposes_seven_authenticated_review_actions() {
    let html = render_live_review_html(
        &[
            json!({
                "kind": "file",
                "path": "changed.txt",
                "action": "edit",
                "cl": "default",
                "diff": "+now"
            }),
            json!({
                "kind": "merge",
                "path": "conflicted.txt",
                "currentRef": "main",
                "otherRef": "topic",
                "result": "pending\n"
            }),
            json!({
                "kind": "mergeChunk",
                "path": "conflicted.txt",
                "chunk": "chunk-id",
                "ordinal": 0,
                "status": "unresolved",
                "base": "base\n",
                "current": "main\n",
                "other": "topic\n"
            }),
        ],
        "sd vdiff",
    )
    .expect("render interactive live review");
    assert!(html.contains("id=\"action-status\""));
    assert!(html.contains("id=\"toggle-live-review\""));
    assert!(html.contains("const actionQuery = new URLSearchParams(location.search)"));
    assert!(html.contains("fetch(\"/action?\" + actionQuery.toString()"));
    assert!(html.contains("fetch(\"/note\" + location.search"));
    assert!(html.contains("fetch(\"/threads\" + location.search"));
    assert!(html.contains("fetch(\"/blame?\" + query.toString())"));
    assert!(html.contains("id=\"review-threads\""));
    assert!(html.contains("Review thread updated"));
    assert!(html.contains("location.hash = new URLSearchParams({ file: file.path, cl: file.cl })"));
    assert!(html.contains("rememberSelection(files[index])"));
    for action in [
        "assign",
        "chunk",
        "revert",
        "revertCl",
        "submitCl",
        "resolveTakeRef",
        "resolveTakeChunk",
    ] {
        assert!(
            html.contains(&format!("action: \"{action}\"")),
            "missing {action} action control"
        );
    }
}

#[test]
fn live_html_seeds_the_worker_revision_before_watching() {
    let html = render_live_review_html_at_revision(
        &[json!({"kind": "file", "path": "changed.txt", "diff": "+now"})],
        "sd vdiff",
        42,
    )
    .expect("render revisioned review");
    assert!(html.contains("const initialLiveRevision = 42;"));
    assert!(html.contains("state.liveRevision > initialLiveRevision"));
}

#[test]
fn history_html_keeps_selected_source_in_the_browser_and_sends_action_authority() {
    let html = render_live_history_review_html_at_revision(
        &[
            json!({"kind": "meta", "head": "working-head"}),
            json!({
                "kind": "file",
                "path": "changed.txt",
                "action": "edit",
                "cl": "default",
                "diff": "+working"
            }),
        ],
        "sd vdiff",
        7,
    )
    .expect("render history review");
    assert!(html.contains("id=\"history-pane\""));
    assert!(html.contains("fetch(\"/sources\" + location.search"));
    assert!(html.contains("fetch(\"/source?\" + query.toString(),"));
    assert!(html.contains("let activeSourceId = \"\";"));
    assert!(html.contains("function setSourceData(records, id)"));
    assert!(html.contains("const selectedKey = currentSelectionKey();"));
    assert!(html.contains("renderFiles(selectedKey);"));
    assert!(html.contains("setSourceData(Array.isArray(result.data) ? result.data : [], id)"));
    assert!(html.contains("actionQuery.set(\"source\", activeSourceId)"));
    assert!(html.contains("if (reviewMutable())"));
    assert!(html.contains("data-review-read-only=\"false\""));
    assert!(html.contains("Working tree"));
    assert!(html.contains("action: \"assign\""));
    assert!(html.contains("fetch(\"/note\" + location.search"));
}

#[test]
fn html_renderer_escapes_records_and_renders_continuous_stream_navigation() {
    let records = vec![
        json!({"kind": "meta", "head": "abc123"}),
        json!({
            "kind": "file",
            "path": "src/<script>alert('path')</script>&\".rs",
            "action": "edit",
            "cl": "default",
            "diff": "@@ -1 +1 @@\n-</script><script>alert('old')</script>\n+safe & sound\n"
        }),
        json!({
            "kind": "file",
            "path": "src/second.rs",
            "action": "add",
            "cl": "feature",
            "diff": "@@ -0,0 +1 @@\n+second\n"
        }),
    ];

    let html = render_review_html(&records, "Review <unsafe> & \"quoted\"")
        .expect("valid normalized records should render");

    assert!(html.starts_with("<!doctype html>"));
    assert!(html.contains("<title>Review &lt;unsafe&gt; &amp; &quot;quoted&quot;</title>"));
    assert!(html.contains("data-file-count=\"2\""));
    assert!(html.contains("id=\"previous-file\""));
    assert!(html.contains("id=\"next-file\""));
    assert!(html.contains("id=\"file-search\""));
    assert!(html.contains("id=\"file-completeness\""));
    assert!(html.contains("id=\"review-stream\""));
    assert!(html.contains("files.forEach((file, index) =>"));
    assert!(html.contains("const section = document.createElement(\"section\");"));
    assert!(html.contains("section.className = \"review-stream-file-section\";"));
    assert!(html.contains("section.id = \"review-file-\" + String(index);"));
    assert!(html.contains("stream.appendChild(section);"));
    assert!(html.contains("directoryName.textContent = row.node.name || \"/\";"));
    assert!(html.contains("directoryCount.textContent = String(row.node.fileCount)"));
    assert!(html.contains("fileName.textContent = row.node.name;"));
    assert!(html.contains("sectionPath.textContent = file.path;"));
    assert!(html.contains("sectionDiff.textContent = file.diff;"));
    assert!(html.contains(
        "button.setAttribute(\"aria-controls\", \"review-file-\" + String(row.node.fileIndex));"
    ));
    assert!(html.contains("section.scrollIntoView({ block: \"start\", behavior: \"smooth\" });"));
    assert!(html.contains(
        "Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src 'none'; connect-src 'none'; object-src 'none'; base-uri 'none'\""
    ));
    assert!(html.contains(r#"src/\u003cscript\u003ealert('path')\u003c/script\u003e\u0026\".rs"#));
    assert!(
        html.contains(r#"-\u003c/script\u003e\u003cscript\u003ealert('old')\u003c/script\u003e"#)
    );
    assert!(html.contains(r#""path":"src/second.rs""#));
    assert!(html.contains(r#""diff":"@@ -0,0 +1 @@\n+second\n""#));
}

#[test]
fn html_browser_tree_filters_and_navigates_current_files_by_path_and_changelist() {
    let html = render_review_html(
        &[
            json!({
                "kind": "file",
                "path": "src/shared.rs",
                "action": "edit",
                "cl": "default",
                "diff": "+default"
            }),
            json!({
                "kind": "file",
                "path": "src/shared.rs",
                "action": "add",
                "cl": "feature",
                "diff": "+feature"
            }),
            json!({
                "kind": "file",
                "path": "src/nested/tool.rs",
                "action": "delete",
                "cl": "tools",
                "diff": "-tool"
            }),
            json!({
                "kind": "file",
                "path": "docs/guide.md",
                "action": "edit",
                "cl": "docs",
                "diff": "+guide"
            }),
        ],
        "Review",
    )
    .expect("tree behavior records should render");

    run_generated_browser_script(
        &html,
        r#"
const list = document.getElementById("file-list");
const search = document.getElementById("file-search");
const position = document.getElementById("file-position");
const stream = document.getElementById("review-stream");
const rows = () => list.children.map(item => item.children[0]);
const directories = () => rows().filter(row => row.classList.contains("path-dir-button"));
const fileButtons = () => rows().filter(row => row.classList.contains("file-button"));

assert.deepEqual(
  directories().map(row => row.getAttribute("data-tree-path")),
  ["docs", "src", "src/nested"],
);
const srcDirectory = directories().find(row => row.getAttribute("data-tree-path") === "src");
assert.equal(srcDirectory.getAttribute("data-file-count"), "3");
const sharedButtons = fileButtons().filter(row => row.getAttribute("data-file-path") === "src/shared.rs");
assert.equal(sharedButtons.length, 2);
assert.notEqual(sharedButtons[0].getAttribute("data-file-key"), sharedButtons[1].getAttribute("data-file-key"));

const featureButton = sharedButtons.find(row => row.getAttribute("data-file-cl") === "feature");
assert.ok(featureButton, "feature changelist row should be present");
const featureIndex = Number(featureButton.getAttribute("aria-controls").replace("review-file-", ""));
featureButton.dispatch("click");
assert.equal(stream.children[featureIndex].classList.contains("active-file"), true, "path and changelist select the feature record");
assert.equal(position.textContent, String(featureIndex + 1) + " of 4 changed files");

srcDirectory.dispatch("click", { preventDefault() {} });
assert.equal(fileButtons().length, 1);
document.dispatch("keydown", {
  key: "ArrowUp",
  target: null,
  preventDefault() { this.prevented = true; },
});
assert.equal(stream.children[featureIndex - 1].classList.contains("active-file"), true, "keyboard navigation works while the directory is collapsed");
assert.equal(position.textContent, "3 of 4 changed files");

search.value = "docs";
search.dispatch("input");
assert.deepEqual(
  directories().map(row => row.getAttribute("data-tree-path")),
  ["docs"],
);
assert.deepEqual(
  fileButtons().map(row => row.getAttribute("data-file-path")),
  ["docs/guide.md"],
);
assert.equal(position.textContent, "1 of 4 changed files · showing 1");
const docsIndex = Number(fileButtons()[0].getAttribute("aria-controls").replace("review-file-", ""));

document.dispatch("keydown", {
  key: "ArrowDown",
  target: null,
  preventDefault() { this.prevented = true; },
});
assert.equal(stream.children[docsIndex].classList.contains("active-file"), true, "filtered keyboard navigation selects the matching record");
assert.equal(position.textContent, "1 of 4 changed files · showing 1");
"#,
    );
}

#[test]
fn html_renderer_rejects_malformed_file_records() {
    let error = render_review_html(
        &[json!({
            "kind": "file",
            "path": "src/missing-diff.rs",
            "action": "edit"
        })],
        "Review",
    )
    .expect_err("a file without a diff must fail");

    assert_eq!(
        error.to_string(),
        "soda: review HTML file record 0 requires string field 'diff'."
    );
}

#[test]
fn html_renderer_renders_single_sided_deleted_content() {
    let html = render_review_html(
        &[json!({
            "kind": "file",
            "path": "deleted.txt",
            "action": "delete",
            "oldContent": "removed\n"
        })],
        "Review",
    )
    .expect("a deletion with only old content must render");
    assert!(html.contains(r#""diff":"@@ -1,1 +1,0 @@\n-removed""#));
}

#[test]
fn html_renderer_rejects_unknown_record_kinds() {
    let unknown = render_review_html(&[json!({"kind": "future"})], "Review")
        .expect_err("unknown record kinds must fail");
    assert_eq!(
        unknown.to_string(),
        "soda: review HTML record 0 has unsupported kind 'future'."
    );
}

#[test]
fn html_renderer_renders_merge_chunks_and_result_as_read_only_content() {
    let html = render_review_html(
        &[
            json!({
            "kind": "merge",
            "path": "src/<conflict>.rs",
            "currentRef": "main",
            "otherRef": "feature",
            "result": "resolved\n",
            "unresolved": 1
            }),
            json!({
                "kind": "mergeChunk",
                "path": "src/<conflict>.rs",
                "chunk": "0",
                "ordinal": 0,
                "status": "unresolved",
                "accepted": null,
                "base": "base\n",
                "current": "main\n",
                "other": "<script>feature</script>\n"
            }),
        ],
        "Review",
    )
    .expect("valid merge records must render");
    assert!(html.contains("data-file-count=\"1\""));
    assert!(html.contains(r#""path":"src/\u003cconflict\u003e.rs""#));
    assert!(html.contains(r#""other":"\u003cscript\u003efeature\u003c/script\u003e\n""#));
    assert!(html.contains("side.textContent = chunk[name]"));
    assert!(html.contains("result.textContent = file.merge.result"));
}

#[test]
fn html_renderer_rejects_orphaned_merge_chunk() {
    let error = render_review_html(
        &[json!({
            "kind": "mergeChunk",
            "path": "src/conflict.rs",
            "chunk": "0",
            "ordinal": 0,
            "status": "unresolved"
        })],
        "Review",
    )
    .expect_err("a merge chunk without its parent must fail");
    assert!(error.to_string().contains("has no matching merge record"));
}
