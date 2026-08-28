// Unit coverage for the vdiff CHROME: the sidebar header (#3 path + branch/stream),
// full file head/tail rendering (#2), and the lazy manifest/per-file boot (#1).
// These assert the renderer artifact (renderVdiffHtml) and the pure helpers it
// ships, in the same string/contract style as the other vdiff renderer tests.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { renderVdiffHtml, type VdiffRecord } from "../../src/vdiff/html.js";
import { fullContextUnifiedDiff, inflateUnifiedDiffToFullContext } from "../../src/vdiff/expandDiff.js";
import { manifestFileRecords, sortVdiffFileRecords } from "../../src/vdiff/bundle.js";
import type { PendingState } from "../../src/domain/types.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

function fileBundle(over?: Partial<VdiffRecord>): VdiffRecord[] {
  return [
    { kind: "meta", head: "abc123", root: "C:/Users/marcusm/repos/soda", branch: "main", stream: "feature-x" },
    {
      kind: "file",
      path: "src/app.ts",
      action: "edit",
      cl: "default",
      oldPath: "src/app.ts",
      newPath: "src/app.ts",
      format: "unified",
      additions: 1,
      deletions: 1,
      oldContent: "a\nb\n",
      newContent: "a\nB\n",
      ...over,
    },
  ];
}

describe("vdiff / sidebar header", () => {
  it("drops the unhelpful Working set overlay label", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.doesNotMatch(html, /Working set overlay/, "the placeholder overlay label is gone");
  });

  it("renders the path and stream from meta, never the git branch, with click-to-copy", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /id="ws-path"/, "a path element heads the sidebar");
    assert.match(html, /id="ws-ref"/, "a stream element heads the sidebar");
    assert.match(html, /meta\.root/, "the path is populated from meta.root");
    assert.match(html, /meta\.stream/, "the stream is populated from meta.stream");
    assert.match(html, /copyGenerated\(root\)/, "clicking the path copies it");
    assert.match(html, /copyGenerated\(stream\)/, "clicking the stream copies it");
    assert.doesNotMatch(html, /meta\.branch/, "the detached git branch is never shown");
  });

  it("summarizes changes as colored add/edit/delete tallies, not a raw file count", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /ws-stat-add/, "added files get a green tally");
    assert.match(html, /ws-stat-edit/, "edited files get a tally");
    assert.match(html, /ws-stat-del/, "deleted files get a tally");
    assert.match(html, /'\+'\+adds/, "adds render with a + marker");
    assert.match(html, /'~'\+edits/, "edits render with a ~ marker");
    assert.match(html, /'-'\+dels/, "deletes render with a - marker");
  });

  it("dedupes stream identity and keeps commit sources explicit", () => {
    const streamHtml = renderVdiffHtml(/* SAFETY: asserted as VdiffRecord[]. */ [
      { kind: "meta", head: "abc123", root: "/repo", branch: "main", stream: "feature", previewKind: "stream", previewStream: "feature" },
      { kind: "file", path: "src/app.ts", action: "edit", cl: "feature", oldPath: "src/app.ts", newPath: "src/app.ts", format: "unified", additions: 1, deletions: 1, oldContent: "a\nb\n", newContent: "a\nB\n" },
    ] as VdiffRecord[]);
    assert.match(streamHtml, /s\.textContent='stream '\+stream/, "stream name is owned by the ws-ref line");
    assert.match(streamHtml, /sourceRedundant=sourceKind==='stream'/, "same-stream source is treated as redundant");
    assert.match(streamHtml, /Read-only preview/, "stream preview keeps a single mode banner");
    assert.match(streamHtml, /Whole stream from base to tip/, "mode banner explains whole-stream scope without restating the name");
    assert.doesNotMatch(streamHtml, /ws-source-value">stream: feature/, "does not restate the same stream under Resolved source");
    assert.match(streamHtml, /sectionTitle\.textContent='Files'/, "file list keeps a single Files heading");
    assert.doesNotMatch(streamHtml, /'Whole stream'/, "file list does not add a second Whole stream heading");

    const commitHtml = renderVdiffHtml(/* SAFETY: asserted as VdiffRecord[]. */ [
      { kind: "meta", head: "abc123", root: "/repo", branch: "main", stream: "default", previewKind: "commit", previewCommit: "abc123" },
      { kind: "file", path: "src/app.ts", action: "edit", cl: "default", oldPath: "src/app.ts", newPath: "src/app.ts", format: "unified", additions: 1, deletions: 1, oldContent: "a\nb\n", newContent: "a\nB\n" },
    ] as VdiffRecord[]);
    assert.match(commitHtml, /Resolved source/i, "commit previews label their resolved source in the header");
    assert.match(commitHtml, /commit: abc123/i, "commit previews render the source label in the header");
  });

  it("compacts sidebar file-list vertical density", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /\.cl-file\{[^}]*padding:2px 8px 2px 12px/, "file rows use tight vertical padding");
    assert.match(html, /\.cl-file\{[^}]*font-size:11px/, "file rows use a denser type size");
    assert.match(html, /\.file-row-meta\{[^}]*flex-direction:row/, "name and stats stay on one row");
    assert.match(html, /\.tree-dir\{[^}]*padding:1px 10px/, "directory rows match the denser list");
    assert.match(html, /#file-search-wrap\{[^}]*padding:6px 10px 4px/, "search chrome is tighter");
  });

  it("defaults Live on only for mutable pending live serve and polls revision cheaply", () => {
    const pending = renderVdiffHtml(fileBundle(), "review", { live: true, liveDefault: true });
    assert.match(pending, /data-live-default="true"/, "mutable pending advertises Live on by default");
    assert.match(pending, /var liveDefault=true/, "client receives liveDefault true for pending");
    assert.match(pending, /if\(liveDefault\)setLiveEnabled\(true\)/, "client enables Live when defaulted");
    assert.match(pending, /['"]\/live['"]/, "client has a cheap live revision probe path");
    assert.match(pending, /function pollLiveRevision/, "client polls revision without full refresh chrome");
    assert.match(pending, /beginLiveRefresh\(\)/, "full refresh still paints refreshing only when applying");

    const stream = renderVdiffHtml(/* SAFETY: asserted as VdiffRecord[]. */ [
      { kind: "meta", head: "abc", root: "/r", branch: "main", stream: "feature", previewKind: "stream", previewStream: "feature", readOnly: true },
      { kind: "file", path: "src/a.ts", action: "edit", cl: "default", oldPath: "src/a.ts", newPath: "src/a.ts", format: "unified", additions: 1, deletions: 0, oldContent: "a\n", newContent: "b\n" },
    ] as VdiffRecord[], "review", { live: true, liveDefault: false });
    assert.match(stream, /data-live-default="false"/, "stream preview stays Live off by default");
    assert.match(stream, /var liveDefault=false/, "client receives liveDefault false for stream preview");
  });

  it("renders file section headers as a single name · path line", () => {
    const html = renderVdiffHtml(/* SAFETY: asserted as VdiffRecord[]. */ [
      { kind: "meta", head: "abc", root: "/r", branch: "main", stream: "default" },
      { kind: "file", path: "src/commands/diff.ts", action: "edit", cl: "default", oldPath: "src/commands/diff.ts", newPath: "src/commands/diff.ts", format: "unified", additions: 1, deletions: 0, oldContent: "a\n", newContent: "b\n" },
    ] as VdiffRecord[]);
    assert.match(html, /review-stream-file-section-title-line/, "heading uses a single title line");
    assert.match(html, /review-stream-file-section-title">diff\.ts</, "bold file name stays first");
    assert.match(html, /review-stream-file-section-sep[^>]*>·</, "middle dot separates name from path context");
    assert.match(html, /review-stream-file-section-path-context">src\/commands</, "path context follows the middle dot");
    assert.doesNotMatch(html, /review-stream-file-section-path">src\/commands\/diff\.ts</, "full path is not a second header line");
    assert.match(html, /\.review-stream-file-section-heading\{[^}]*flex-direction:row|\.review-stream-file-section-title-line\{[^}]*display:flex/, "header layout is single-row");
  });

  it("soft-wraps long diff text instead of clipping at the card edge", () => {
    const html = renderVdiffHtml(fileBundle());
    // Unified (and split body) cells must wrap long preformatted text so the
    // file card never hard-clips mid-token at the pane edge.
    assert.match(html, /\.dtbl\{[^}]*table-layout:fixed/, "diff tables stay within the card width");
    assert.match(html, /\.dtbl \.tx\{[^}]*white-space:pre-wrap/, "diff text soft-wraps while keeping spaces");
    assert.match(html, /\.dtbl \.tx\{[^}]*overflow-wrap:anywhere|\.dtbl \.tx\{[^}]*word-break:break-word/, "long unbreakable tokens wrap inside the cell");
    assert.doesNotMatch(html, /\.dtbl \.tx\{[^}]*white-space:pre[;}]/, "no non-wrapping pre mode on body cells");
    assert.doesNotMatch(html, /\.dtbl\.split td\.tx\{[^}]*text-overflow:ellipsis/, "split mode does not hide overflow behind ellipsis");
  });

  it("paints empty sidebar and content chrome truly black", () => {
    const html = renderVdiffHtml(fileBundle());
    // Unused canvas (file-list remainder, stream gutters, short-line ends) must
    // read as pure black, not raised GitHub gray surface slabs.
    assert.match(html, /:root\{[^}]*--bg:#000(?:000)?[;}]/, "canvas token is pure black");
    assert.match(html, /#sidebar\{[^}]*background:var\(--bg\)/, "files pane empty chrome is black");
    assert.match(html, /#cl-list\{[^}]*background:var\(--bg\)|#cl-list\{[^}]*flex:1/, "file list fills with black canvas");
    assert.match(html, /#file-pane\{[^}]*background:var\(--bg\)/, "diff pane empty chrome is black");
    assert.match(html, /#pane-content\{[^}]*background:var\(--bg\)/, "scroll canvas is black");
    assert.match(html, /\.review-stream-main\{[^}]*background:var\(--bg\)/, "stream main empty regions are black");
    assert.match(html, /\.review-stream-file-section\{[^}]*background:var\(--bg\)/, "file cards do not leave gray empty cells");
  });

  it("uses Hunk-style line chrome: left border, no +/-, gray unmodified gap, no row rules", () => {
    const html = renderVdiffHtml(fileBundle());
    // Change identity is color + left accent, not GitHub +/- glyphs.
    assert.match(
      html,
      /\.dtbl tr\.add\{[^}]*box-shadow:inset[^}]*#3fb950|\.dtbl tr\.add\{[^}]*border-left:[^}]*#3fb950/,
      "added lines paint a green left accent",
    );
    assert.match(
      html,
      /\.dtbl tr\.del\{[^}]*box-shadow:inset[^}]*#f85149|\.dtbl tr\.del\{[^}]*border-left:[^}]*#f85149/,
      "deleted lines paint a red left accent",
    );
    assert.match(html, /\.dtbl \.mk\{[^}]*(?:width:0|display:none)/, "marker column is collapsed");
    assert.doesNotMatch(
      html,
      /var mark=t==='add'\?'\+'/,
      "unified builder does not emit + glyphs",
    );
    assert.doesNotMatch(
      html,
      /mk\.textContent=kind==='del'\?'-'/,
      "split builder does not emit - glyphs",
    );
    // Collapsed unmodified gap reads as a solid gray band, not a blue wash.
    assert.match(
      html,
      /\.elide-row\{[^}]*background:(?:#161b22|#21262d|var\(--surface\))/,
      "unmodified gap uses raised gray",
    );
    // No hairline between every diff row.
    assert.doesNotMatch(html, /\.dtbl tr\{[^}]*border-bottom:/, "diff rows have no per-line borders");
  });

  it("centers the unmodified-gap label in one full-width elide cell", () => {
    const html = renderVdiffHtml(/* SAFETY: asserted as VdiffRecord[]. */ [
      { kind: "meta", head: "abc123", root: "/repo", branch: "main", stream: "default" },
      {
        kind: "file",
        path: "src/app.ts",
        action: "edit",
        cl: "default",
        oldPath: "src/app.ts",
        newPath: "src/app.ts",
        format: "unified",
        additions: 1,
        deletions: 0,
        oldContent: "a\n",
        newContent: "b\n",
      },
    ] as VdiffRecord[]);

    // Line-range in the 46px .ln column overflows into the label ("417-948s32…").
    // One centered tx cell spans the row; no first-last range in a .ln cell.
    const elideStart = html.indexOf("function buildElideRow");
    const elideEnd = html.indexOf("function buildRow", elideStart);
    assert.ok(elideStart >= 0 && elideEnd > elideStart, "buildElideRow is present before buildRow");
    const elideFn = html.slice(elideStart, elideEnd);
    assert.equal(elideFn.includes("ln.textContent"), false, "elide row does not put a line range in .ln");
    assert.match(elideFn, /td\.colSpan\s*=\s*colSpan\|\|3/, "unified elide cell spans the row");
    assert.match(elideFn, /td\.textContent\s*=\s*formatUnmodifiedGapLabel/, "elide label is unmodified-gap wording");
    assert.match(
      html,
      /\.elide-row \.tx\{[^}]*text-align:\s*center/,
      "unmodified gap label is center-aligned",
    );
    // Split elide uses the same centered label helper, not a separate "Show N unchanged" string.
    const splitElideStart = html.indexOf("function buildSplitElideRow");
    const splitElideEnd = html.indexOf("function buildSplitRow", splitElideStart);
    assert.ok(splitElideStart >= 0 && splitElideEnd > splitElideStart, "buildSplitElideRow is present");
    const splitElideFn = html.slice(splitElideStart, splitElideEnd);
    assert.match(splitElideFn, /td\.textContent\s*=\s*formatUnmodifiedGapLabel/, "split elide reuses formatUnmodifiedGapLabel");
    assert.equal(splitElideFn.includes("unchanged line"), false, "split elide drops the old Show-unchanged wording");
  });

  it("uses Hunk-style file status chrome in the list and file header", () => {
    const html = renderVdiffHtml(/* SAFETY: asserted as VdiffRecord[]. */ [
      { kind: "meta", head: "abc123", root: "/repo", branch: "main", stream: "default" },
      { kind: "file", path: "src/app.ts", action: "edit", cl: "default", oldPath: "src/app.ts", newPath: "src/app.ts", format: "unified", additions: 1, deletions: 0, oldContent: "a\n", newContent: "b\n" },
      { kind: "file", path: "src/new.ts", action: "add", cl: "default", oldPath: "src/new.ts", newPath: "src/new.ts", format: "unified", additions: 1, deletions: 0, oldContent: "", newContent: "b\n" },
    ] as VdiffRecord[]);

    // Compact right-side single letters, not left MOD/ADD pills.
    assert.match(html, /class="file-name">app\.ts<\/span>[\s\S]*?<span class="file-action act-edit"[^>]*>M<\/span>/, "edit status is a trailing M");
    assert.match(html, /class="file-name">new\.ts<\/span>[\s\S]*?<span class="file-action act-add"[^>]*>A<\/span>/, "add status is a trailing A");
    assert.doesNotMatch(html, /class="file-action[^"]*"[^>]*>(?:MOD|ADD|EDI|DEL|REN)</, "no multi-letter status pills in the file list");
    assert.match(html, /\.file-action\{[^}]*(?:background:transparent|background:none)/, "status letters are not filled chips");
    assert.match(html, /\.cl-file\{[^}]*grid-template-columns:minmax\(0,1fr\)\s+auto/, "status letter sits on the right column");
    // Active file gets a clear border, not only a tint.
    assert.match(
      html,
      /\.cl-file\.active\{[^}]*(?:box-shadow:inset 0 0 0 1px|outline:1px solid|border:1px solid)/,
      "active file row has a visible border",
    );

    // Document pane drops the redundant EDIT/ADD action chip.
    assert.doesNotMatch(html, /class="review-stream-file-section-action/, "file header has no action pill");
    // Keep action on the header attribute for tooling, without visible chip text.
    assert.match(html, /data-review-stream-file-header[^>]*data-review-stream-file-action="edit"/, "header still carries action metadata");

    // One-line file header sits on a gray band.
    assert.match(
      html,
      /\.review-stream-file-section-header\{[^}]*background:(?:#161b22|#21262d|var\(--surface\))/,
      "file header uses a raised gray band",
    );
  });

  it("mirrors the sidebar active blue highlight onto the selected document section", () => {
    const html = renderVdiffHtml(/* SAFETY: asserted as VdiffRecord[]. */ [
      { kind: "meta", head: "abc123", root: "/repo", branch: "main", stream: "default" },
      {
        kind: "file",
        path: "src/app.ts",
        action: "edit",
        cl: "default",
        oldPath: "src/app.ts",
        newPath: "src/app.ts",
        format: "unified",
        additions: 1,
        deletions: 0,
        oldContent: "a\n",
        newContent: "b\n",
      },
    ] as VdiffRecord[]);

    // Client already toggles .active-file on the selected section; right pane uses outer border only.
    assert.match(
      html,
      /function updateActiveReviewStreamSelection\([\s\S]*?classList\.add\('active-file'\)/,
      "selection sync marks the document section active-file",
    );
    assert.match(
      html,
      /\.review-stream-file-section\.active-file\{[^}]*\bborder-color:[^;]*(?:#58a6ff|rgba\(88,166,255)/,
      "active document section has a single outer blue border",
    );
    assert.doesNotMatch(
      html,
      /\.review-stream-file-section\.active-file\{[^}]*(?:background:var\(--sel\)|background:rgba\(56,139,253)/,
      "active document section does not fill with selection blue",
    );
    assert.doesNotMatch(
      html,
      /\.review-stream-file-section\.active-file\{[^}]*box-shadow:/,
      "active document section does not double the border with inset shadow",
    );
    assert.doesNotMatch(
      html,
      /\.review-stream-file-section\.active-file \.review-stream-file-section-header\{/,
      "active state does not recolor the inner file header band",
    );
  });

  it("hides synthetic stream CL badges and groups real CLs into named boxes", () => {
    const streamHtml = renderVdiffHtml(/* SAFETY: asserted as VdiffRecord[]. */ [
      { kind: "meta", head: "abc123", root: "/repo", branch: "main", stream: "extract-file-index", previewKind: "stream", previewStream: "extract-file-index" },
      { kind: "file", path: "src/app.ts", action: "edit", cl: "extract-file-index", oldPath: "src/app.ts", newPath: "src/app.ts", format: "unified", additions: 1, deletions: 0, oldContent: "a\n", newContent: "b\n" },
      { kind: "file", path: "src/other.ts", action: "edit", cl: "extract-file-index", oldPath: "src/other.ts", newPath: "src/other.ts", format: "unified", additions: 1, deletions: 0, oldContent: "a\n", newContent: "b\n" },
    ] as VdiffRecord[]);
    assert.doesNotMatch(streamHtml, /class="file-cl"/, "stream-named synthetic CL is not painted per file");
    assert.doesNotMatch(streamHtml, /class="cl-group"/, "synthetic stream bucket does not create CL boxes");
    assert.doesNotMatch(streamHtml, /class="cl-group-name"[^>]*>extract-file-index</, "stream name is not restated as a CL group label");
    assert.doesNotMatch(streamHtml, /id="cl-files"[\s\S]*?>extract-file-index</, "stream name is not restated inside the file list markup");

    const multiHtml = renderVdiffHtml(/* SAFETY: asserted as VdiffRecord[]. */ [
      { kind: "meta", head: "abc123", root: "/repo", branch: "main", stream: "default" },
      { kind: "file", path: "src/a.ts", action: "edit", cl: "alpha", oldPath: "src/a.ts", newPath: "src/a.ts", format: "unified", additions: 1, deletions: 0, oldContent: "a\n", newContent: "b\n" },
      { kind: "file", path: "src/b.ts", action: "edit", cl: "beta", oldPath: "src/b.ts", newPath: "src/b.ts", format: "unified", additions: 1, deletions: 0, oldContent: "a\n", newContent: "b\n" },
      { kind: "file", path: "src/c.ts", action: "edit", cl: "default", oldPath: "src/c.ts", newPath: "src/c.ts", format: "unified", additions: 1, deletions: 0, oldContent: "a\n", newContent: "b\n" },
    ] as VdiffRecord[]);
    assert.match(multiHtml, /class="cl-group"[^>]*data-cl-group="alpha"/, "named CL alpha gets a box");
    assert.match(multiHtml, /class="cl-group"[^>]*data-cl-group="beta"/, "named CL beta gets a box");
    assert.match(multiHtml, /class="cl-group-name"[^>]*>alpha</, "CL name sits in the group header");
    assert.match(multiHtml, /\.cl-group-head\{[^}]*justify-content:flex-end/, "CL name is right-aligned in the box");
    assert.doesNotMatch(multiHtml, /class="file-cl"/, "per-file CL badges are replaced by group headers");
    assert.match(multiHtml, /data-cl-file="src\/c\.ts"/, "default-CL files still render outside named boxes");
    assert.match(multiHtml, /function isAnonymousCl\(/, "client paint shares the synthetic-CL hide rule");
    assert.match(multiHtml, /className='cl-group'/, "client re-render builds CL boxes");
  });
});

describe("vdiff / toolbar controls", () => {
  it("ships a client script that is valid JavaScript", () => {
    const html = renderVdiffHtml(fileBundle());
    const scripts = [...html.matchAll(/<script(?![^>]*application\/json)[^>]*>([\s\S]*?)<\/script>/g)].map((m) => m[1]);
    assert.ok(scripts.length > 0, "an executable client script is present");
    for (const script of scripts) {
      // Compiles the IIFE without running it; a stray real newline inside a JS
      // string literal (an unescaped \n in the template) throws here.
      assert.doesNotThrow(() => new Function(script), "the client script must parse");
    }
  });

  it("ships browser perf hooks behind a perfEnabled gate", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /perfEnabled/, "the client script includes a perfEnabled gate");
    assert.match(html, /clientPerfEvent/, "the client script exposes a clientPerfEvent helper");
    assert.match(html, /clientPerfSpan/, "the client script exposes a clientPerfSpan helper");
    for (const [eventName, message] of [
      ["data-load", "data load perf events are emitted behind the gate"],
      ["file-fetch", "file fetch perf events are emitted behind the gate"],
      ["cache-hit", "cache hit perf events are emitted behind the gate"],
      ["cache-miss", "cache miss perf events are emitted behind the gate"],
      ["active-file-render", "active file render perf events are emitted behind the gate"],
    ] as const) {
      assert.match(
        html,
        new RegExp(`if\\s*\\(\\s*perfEnabled\\s*\\)[\\s\\S]*?clientPerfEvent\\(\\s*["']${eventName}["']`, "s"),
        message,
      );
    }
  });

  it("renders the context control as a Changes/All segmented toggle, not a switch", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /data-ctx-mode="changes" class="seg-btn ctx-btn active"[^>]*>Changes/, "Changes is the default segment");
    assert.match(html, /data-ctx-mode="all" class="seg-btn ctx-btn"[^>]*>All/, "All is the second segment");
    assert.doesNotMatch(html, /class="switch"/, "the old toggle switch is gone");
    assert.doesNotMatch(html, /Show unchanged context/, "the old text button is gone");
  });

  it("renders Unified and Split as a joined horizontal segmented control", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /class="seg"/, "a segmented control wraps the views");
    assert.match(html, /class="seg-btn view-btn active"[^>]*>Unified/, "Unified is the first segment");
    assert.match(html, /class="seg-btn view-btn"[^>]*>Split/, "Split is the second segment");
  });

  it("renders Refresh as an icon button", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /id="refresh-data" class="icon-btn"/, "refresh is an icon button");
    assert.match(html, /<svg/, "the refresh icon ships an svg");
    assert.match(html, /\.icon-btn\.spinning\{[^}]*background:#da3633/, "the spinning refresh button has a red background");
    assert.match(html, /refreshBtn\.disabled=busy/, "the refresh button is disabled for the full busy interval");
    assert.match(html, /refreshBtn\.setAttribute\('aria-busy',busy\?'true':'false'\)/, "the refresh button exposes its busy state");
    assert.doesNotMatch(html, />Refresh</, "the old refresh text label is gone");
  });

  it("uses arrow review navigation controls wired to client handlers", () => {
    const html = renderVdiffHtml(fileBundle());
    // Up/down = hunk starts; left/right = changed lines across hunks.
    assert.match(html, /aria-label="Previous hunk"[^>]*>↑/, "previous hunk uses an up arrow");
    assert.match(html, /aria-label="Next hunk"[^>]*>↓/, "next hunk uses a down arrow");
    assert.match(html, /aria-label="Previous line"[^>]*>←/, "previous line uses a left arrow");
    assert.match(html, /aria-label="Next line"[^>]*>→/, "next line uses a right arrow");
    assert.match(html, /class="review-stream-nav-pair"[^>]*data-review-stream-hunk-nav/, "hunk arrows are visually paired");
    assert.match(html, /class="review-stream-nav-pair"[^>]*data-review-stream-line-nav/, "line arrows are visually paired");
    assert.match(html, /function navigateReviewStreamHunk/, "hunk arrows call a hunk-start navigation helper");
    assert.match(html, /function navigateReviewStreamLine/, "line arrows call a line navigation helper");
    assert.match(html, /function listReviewStreamHunkStarts/, "hunk nav collects contiguous change-run starts");
    assert.match(
      html,
      /function listReviewStreamHunkStarts\([\s\S]*?previousElementSibling/,
      "hunk starts are rows whose previous sibling is not a changed line",
    );
    assert.match(
      html,
      /function navigateReviewStreamLine\([\s\S]*?data-context-menu/,
      "line nav walks every changed row",
    );
    assert.doesNotMatch(html, /data-review-stream-prev-file|data-review-stream-next-file/, "pane-bar arrows no longer jump whole files");
    assert.doesNotMatch(html, /aria-label="Previous file"|aria-label="Next file"/, "file jump labels are gone from the pane bar");
    assert.match(html, /function scrollReviewStreamTo/, "navigation scrolls the review stream scroller directly");
    assert.match(html, /main\.scrollTo\(\{top:targetTop,behavior:'smooth'\}\)/, "navigation uses the review stream scroll container");
    assert.doesNotMatch(html, /row\.scrollIntoView/, "line/hunk navigation does not rely on row scrollIntoView");
    assert.doesNotMatch(html, /section\.scrollIntoView/, "navigation does not rely on section scrollIntoView");
    assert.doesNotMatch(html, /border-radius:999px;background:rgba\(88,166,255,.08\)/, "navigation has no enveloping pill");
    assert.doesNotMatch(html, /Loading later files in background/, "loading is shown through the refresh spinner");
    assert.doesNotMatch(html, /data-review-stream-view-mode="auto"/, "review stream does not ship a second auto layout control");
  });

  it("keeps change overview markers on the overall scrollbar, not inside diff tables", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /data-change-overview="scrollbar"/, "the overview rail belongs to the review stream scrollbar");
    assert.match(html, /function updateChangeOverview/, "the client can recompute marker positions");
    assert.match(html, /requestAnimationFrame\(updateChangeOverview\)/, "layout changes refresh marker positions");
    assert.match(html, /main\.scrollHeight/, "marker positions are based on the scrollable content height");
    assert.doesNotMatch(html, /diff-with-overview/, "diff tables do not carry their own overview rail");
    assert.doesNotMatch(html, /appendChangeOverview\(wrap,rows\)/, "file renderers do not inject rails into table wrappers");
  });

  it("hosts review navigation on the pane bar and keeps the overview lane on content", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /id="pane-bar"[\s\S]*data-review-stream-navigation[\s\S]*id="pane-content"/, "hunk/line nav sits on the pane bar above content");
    assert.doesNotMatch(html, /review-stream-toolbar/, "the dedicated review-stream toolbar row is gone");
    assert.match(html, /\.review-stream-progressive-controls\{[^}]*margin-left:auto/, "nav stays right-aligned on the pane bar");
    assert.match(html, /\.review-stream-main\{[^}]*padding:12px 40px 24px 16px/, "scrollable content keeps the right-side safe lane");
    assert.match(html, /\.change-overview\{[^}]*top:12px/, "overview rail starts at content top without the old toolbar offset");
  });

  it("colors and coalesces change overview markers from contiguous changed rows", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /function buildChangeOverviewRuns/, "overview markers are built from coalesced change runs");
    assert.match(html, /marker\.style\.height=/, "large contiguous blocks are represented by marker height, not only repeated dots");
    assert.match(html, /querySelector\('\.del,\.add'\)/, "split rows derive red or green from their changed half instead of the neutral row class");
  });

  it("renders a blame toggle and wires the client to /blame", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /id="blame-toggle"/, "a blame toggle control is present");
    assert.match(html, /data-blame-toggle/, "the blame control is wired as a toolbar button");
    assert.match(html, /\/blame/, "the client targets the /blame endpoint");
    assert.match(html, /liveBlameUrl/, "the client computes a live blame URL");
    assert.match(html, /fetch\(liveBlameUrl/, "the client fetches blame lazily when enabled");
  });

  it("maps blame payloads per line and merges only identical adjacent blocks", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /function guardBlameResponse/, "stale blame responses are guarded");
    assert.match(html, /function buildBlameCacheKey/, "blame results are cached by signature");
    assert.match(html, /function mapBlameRowsToDiffRows/, "blame payload rows are mapped to diff rows per line");
    assert.match(html, /row\.newLine!=null&&row\.newLine!==''/, "added and context rows are keyed by target line numbers");
    assert.match(html, /row\.oldLine/, "deleted rows are keyed by old-side line numbers");
    assert.match(html, /blameData\.old/, "deleted rows use blame loaded from old content");
    assert.match(html, /blameData\.target/, "added and context rows use target-side blame");
    assert.match(html, /encodeURIComponent\(side\)/, "blame requests explicitly select their old or target side");
    assert.match(html, /function needsOldSideBlame/, "the client detects whether a file has deleted rows");
    assert.match(html, /return needsOld\?ensureBlameSideForFile\(f,'old',token\):Promise\.resolve\(\)/, "active-file rendering skips old-side requests when no rows were deleted");
    assert.doesNotMatch(html, /Deleted line \(old-side blame unavailable\)/, "deleted rows no longer use the old-side placeholder");
    assert.match(html, /function buildBlameBlockSpans/, "adjacent identical blame metadata produce merged spans");
    assert.match(html, /var showBlame=!!blameData/, "normal diff rows do not get a blame gutter until blame is enabled");
    assert.match(html, /if\(showBlame\)\{[\s\S]*tr\.appendChild\(blameEl\)/, "the blame cell is appended only when blame data is active");
  });

  it("renders human-readable blame details instead of raw commit-only labels", () => {
    const html = renderVdiffHtml(fileBundle());

    assert.match(html, /record\.author/, "blame rows include the author returned by the server");
    assert.match(html, /record\.summary/, "blame rows include the commit summary returned by the server");
    assert.match(html, /record\.date/, "blame rows include the commit date returned by the server");
    assert.match(html, /function formatBlameDate/, "blame dates use a dedicated display formatter");
    assert.match(html, /toLocaleString\(\)/, "blame dates are displayed in the browser's local time");
    assert.match(html, /makeBlameEntry\('uncommitted','uncommitted','Uncommitted target-side change'\)/, "all-zero synthetic blame is explained as an uncommitted target-side change");
    assert.doesNotMatch(html, /makeBlameEntry\('committed',commit\.length>8\?commit\.slice\(0,8\):commit,'Committed '\+commit\)/, "committed blame does not degrade to commit-only text");
  });

  it("copies the full blame tooltip when a blame entry is activated", () => {
    const html = renderVdiffHtml(fileBundle());

    assert.match(html, /blameEl\.setAttribute\('role','button'\)/, "visible blame entries expose button semantics");
    assert.match(html, /blameEl\.tabIndex=0/, "visible blame entries are keyboard focusable");
    assert.match(html, /copyGenerated\(blameEl\.title\)/, "activation copies the complete tooltip text");
    assert.match(html, /blameEl\.addEventListener\('click'/, "pointer activation copies blame information");
    assert.match(html, /e\.key==='Enter'\|\|e\.key===' '/, "keyboard activation supports Enter and Space");
  });

  it("ships an aligned single-table split renderer with unique elide groups", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /function buildSplitRow/, "split builds paired rows");
    assert.match(html, /function appendSplitHalf/, "split renders each side half");
    assert.match(html, /dtbl split/, "split rows live in one aligned table");
    assert.match(html, /'s'\+\(\+\+group\)/, "split elide groups use a distinct id space from unified");
  });
});

describe("vdiff / full file context", () => {
  type BigFileResultContract = { oldText: string; newText: string };
function bigFile(): BigFileResultContract {
    const oldLines: string[] = [];
    for (let i = 1; i <= 20; i++) {
      oldLines.push("line" + i);
    }
    const newLines = oldLines.slice();
    newLines[9] = "CHANGED";
    return { oldText: oldLines.join("\n") + "\n", newText: newLines.join("\n") + "\n" };
  }

  it("emits the complete file as context around the change", () => {
    const { oldText, newText } = bigFile();
    const diff = fullContextUnifiedDiff(oldText, newText);
    assert.match(diff, /@@ -1,20 \+1,20 @@/, "the hunk header spans the whole file");
    assert.match(diff, /^ line1$/m, "the first line is kept as context (file head)");
    assert.match(diff, /^ line20$/m, "the last line is kept as context (file tail)");
    assert.match(diff, /^-line10$/m, "the removed line is present");
    assert.match(diff, /^\+CHANGED$/m, "the added line is present");
  });

  it("expands a file far past the old table cap", () => {
    // Full context used to be gated on oldLines * newLines, so a record over
    // that product reached the viewer with no diff at all and the browser was
    // left to build the same quadratic table itself.
    const lines = 30_000;
    const oldLines = Array.from({ length: lines }, (_, i) => `line${i}`);
    const newLines = oldLines.slice();
    newLines[15_000] = "CHANGED";
    const started = Date.now();
    const diff = fullContextUnifiedDiff(oldLines.join("\n") + "\n", newLines.join("\n") + "\n");
    const elapsed = Date.now() - started;
    assert.match(diff, /@@ -1,30000 \+1,30000 @@/, "the header spans the whole file");
    assert.match(diff, /^ line0$/m, "the file head is context");
    assert.match(diff, /^ line29999$/m, "the file tail is context");
    assert.match(diff, /^-line15000$/m, "the removed line is present");
    assert.match(diff, /^\+CHANGED$/m, "the added line is present");
    assert.equal(diff.split("\n").length, lines + 2, "every line plus the header and the added line");
    assert.ok(elapsed < 5_000, `full context should stay fast, took ${elapsed} ms`);
  });

  it("expands a clipped git diff to full file context in the embedded bundle", () => {
    const { oldText, newText } = bigFile();
    // A realistic git hunk: three lines of context around the line-10 change.
    const clipped = [
      "@@ -7,7 +7,7 @@",
      " line7",
      " line8",
      " line9",
      "-line10",
      "+CHANGED",
      " line11",
      " line12",
      " line13",
    ].join("\n");
    const bundle: VdiffRecord[] = [
      { kind: "meta", head: "abc123", root: "/repo", branch: "main", stream: "default" },
      {
        kind: "file",
        path: "src/big.ts",
        action: "edit",
        cl: "default",
        oldPath: "src/big.ts",
        newPath: "src/big.ts",
        format: "unified",
        additions: 1,
        deletions: 1,
        diff: clipped,
        oldContent: oldText,
        newContent: newText,
      },
    ];
    const html = renderVdiffHtml(bundle);
    assert.match(html, /@@ -1,20 \+1,20 @@/, "the embedded diff spans the whole file");
    assert.doesNotMatch(html, /@@ -7,7 \+7,7 @@/, "the clipped hunk header is replaced");
  });

  it("inflates a clipped git diff to full file context using only the new content", () => {
    // A real git hunk keeps three lines of context around the change; the file
    // head and tail are absent. Inflation must re-add them from the new content.
    const clipped = [
      "@@ -3,7 +3,7 @@",
      " line3",
      " line4",
      " line5",
      "-line6",
      "+CHANGED6",
      " line7",
      " line8",
      " line9",
    ].join("\n");
    const newLines: string[] = [];
    for (let i = 1; i <= 12; i++) {
      newLines.push(i === 6 ? "CHANGED6" : "line" + i);
    }
    const full = inflateUnifiedDiffToFullContext(clipped, newLines.join("\n") + "\n");
    assert.match(full, /@@ -1,12 \+1,12 @@/, "the inflated hunk header spans the whole file");
    assert.match(full, /^ line1$/m, "the file head is reachable");
    assert.match(full, /^ line12$/m, "the file tail is reachable");
    assert.match(full, /^-line6$/m, "the removed line is preserved");
    assert.match(full, /^\+CHANGED6$/m, "the added line is preserved");
    assert.match(full, /^ line10$/m, "lines after the change are reachable");
  });

  it("does not synthesize full context across a hunk that jumps old and target line positions", () => {
    const clipped = [
      "@@ -250,1 +208,0 @@",
      "-moved scenario",
    ].join("\n");
    const target = Array.from({ length: 299 }, (_, index) => `line${index + 1}`).join("\n") + "\n";

    const full = inflateUnifiedDiffToFullContext(clipped, target);

    assert.equal(
      full,
      clipped,
      "target-only expansion must not silently invent old-side context for the missing lines",
    );
  });
});

describe("vdiff / lazy file loading", () => {
  it("ships a per-file fetch path so file bodies load on demand", () => {
    const html = renderVdiffHtml([{ kind: "meta", head: "h", root: "/r", branch: "main", stream: "default" }]);
    assert.match(html, /liveFileUrl/, "the client computes a per-file URL");
    assert.match(html, /'\/file'/, "the client targets the /file route");
    assert.match(html, /loadFileBody/, "the client lazily loads a file body on selection");
    assert.match(html, /function ensureFileLoaded\(f\)[\s\S]*?var key=fileKey\(f\)[\s\S]*?\(liveFileUrl\|\|'\/file'\)[\s\S]*?path=/, "the per-file loader fetches /file with the selected file path");
    assert.match(html, /if\(liveFileUrl&&activeFile&&!activeMergePath&&!recordHasBody\(activeFile\)&&!loadedFiles\[fileKey\(activeFile\)\]\)/, "unchanged refresh preserves a cached active file body");
  });

  it("projects pending changelists to lightweight file rows with no content", () => {
    const pending: PendingState = {
      version: 2,
      changelists: {
        default: {
          description: "",
          files: [
            { workspacePath: "/r/src/a.ts", depotPath: "//depot/src/a.ts", action: "edit", type: "text", haveRev: "abc", openedAt: "" },
          ],
          createdAt: "",
          updatedAt: "",
        },
        feature: {
          description: "",
          files: [
            { workspacePath: "/r/src/b.ts", depotPath: "//depot/src/b.ts", action: "add", type: "text", haveRev: "0", openedAt: "" },
          ],
          createdAt: "",
          updatedAt: "",
        },
      },
    };
    const recs = manifestFileRecords(pending);
    assert.equal(recs.length, 2, "one row per opened file");
    for (const rec of recs) {
      assert.equal(rec.kind, "file");
      assert.ok(isRuntimeString(rec.path) && rec.path, "carries a path");
      assert.ok(rec.cl === "default" || rec.cl === "feature", "carries the owning changelist");
      assert.ok(!("diff" in rec) && !("oldContent" in rec) && !("newContent" in rec), "carries no heavy diff or content fields");
    }
    assert.deepEqual(recs.map((rec) => rec.path), ["src/a.ts", "src/b.ts"], "manifest rows sort by path");
    assert.deepEqual(recs.map((rec) => rec.cl), ["default", "feature"], "path sorting preserves owning changelists");
  });

  it("sorts vdiff file records at the source so fetch queues follow full-path order", () => {
    const records = sortVdiffFileRecords([
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/zeta.ts", cl: "z" },
      { kind: "merge", path: "conflict.ts" },
      { kind: "file", path: "README.md", cl: "docs" },
      { kind: "file", path: "src/alpha.ts", cl: "a" },
    ]);

    assert.deepEqual(records.map((record) => record.kind), ["meta", "file", "file", "file", "merge"]);
    assert.deepEqual(records.filter((record) => record.kind === "file").map((record) => record.path), ["README.md", "src/alpha.ts", "src/zeta.ts"]);
  });
});
