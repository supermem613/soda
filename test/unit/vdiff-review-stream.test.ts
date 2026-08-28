import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { renderVdiffHtml, type VdiffRecord } from "../../src/vdiff/html.js";
import { getReviewStreamFileAdditions, getReviewStreamFileDeletions, getReviewStreamFileName, getReviewStreamFilePathContext, getReviewStreamFiles } from "../../src/vdiff/reviewStream.js";

describe("vdiff review stream planning", () => {
  it("renders a manifest-backed continuous review stream shell with left-pane jump targets", () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
      { kind: "file", path: "src/beta.ts", cl: "cl-b", action: "add" },
      { kind: "file", path: "src/gamma.ts", cl: "cl-a", action: "delete" },
    ];

    const html = renderVdiffHtml(manifest);

    assert.equal((html.match(/class="continuous-review-stream/g) || []).length, 1, "the shell renders exactly one continuous stream container");
    assert.match(html, /data-review-stream-left-pane/);
    assert.ok((html.match(/data-review-stream-file-row/g) || []).length > 0, "the existing sidebar rows carry review-stream file row markers");
    assert.ok((html.match(/class="cl-file"/g) || []).length > 0, "the existing sidebar rows are rendered in the shell");
    assert.match(html, /data-review-stream-jump-target/);
    assert.doesNotMatch(html, /class="review-stream-left-pane"/);
    assert.match(html, /src\/alpha\.ts/);
    assert.match(html, /src\/beta\.ts/);
    assert.match(html, /src\/gamma\.ts/);
    assert.match(html, /data-review-stream-jump-target[^>]*src\/gamma\.ts/);
  });

  it("exposes working arrow navigation markers without a background-loading message", () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
      { kind: "file", path: "src/beta.ts", cl: "cl-b", action: "add" },
      { kind: "file", path: "src/gamma.ts", cl: "cl-a", action: "delete" },
    ];

    const html = renderVdiffHtml(manifest);

    assert.match(html, /data-review-stream-next-hunk/);
    assert.match(html, /data-review-stream-prev-hunk/);
    assert.match(html, /data-review-stream-next-line/);
    assert.match(html, /data-review-stream-prev-line/);
    assert.match(html, /aria-label="Previous hunk"[^>]*>↑/);
    assert.match(html, /aria-label="Next hunk"[^>]*>↓/);
    assert.match(html, /aria-label="Previous line"[^>]*>←/);
    assert.match(html, /aria-label="Next line"[^>]*>→/);
    assert.doesNotMatch(html, /data-review-stream-next-file|data-review-stream-prev-file/);
    assert.doesNotMatch(html, /Loading later files in background/);
  });

  it("exposes thread add, scrollbar ticks, and next/prev thread controls", () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
    ];

    const html = renderVdiffHtml(manifest);

    assert.match(html, /data-review-stream-thread-nav/);
    assert.match(html, /data-review-stream-prev-thread/);
    assert.match(html, /data-review-stream-next-thread/);
    assert.match(html, /aria-label="Previous thread"/);
    assert.match(html, /aria-label="Next thread"/);
    assert.match(html, /change-overview-marker\.thread/);
    assert.match(html, /\.thread-add\{/);
    assert.match(html, /btn\.title='Add note'/);
    assert.match(html, /function navigateReviewThread\(/);
    assert.match(html, /paintThreadOverviewMarks\(/);
    assert.match(
      html,
      /#pane-bar\{[^}]*padding:6px 44px 6px 12px/,
      "pane-bar keeps thread nav clear of the fixed thread badge",
    );
  });

  it("omits a duplicate actor from the thread message head", () => {
    const html = renderVdiffHtml([
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
    ]);

    assert.match(
      html,
      /actor&&actor!==role/,
      "thread message head skips actor when it repeats role (human · human)",
    );
    assert.match(html, /head\.textContent=parts\.join\(' · '\)/);
  });

  it("disables note navigation when there are no notes", () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
    ];

    const html = renderVdiffHtml(manifest);

    assert.match(html, /data-review-stream-prev-thread[^>]*\bdisabled\b/);
    assert.match(html, /data-review-stream-next-thread[^>]*\bdisabled\b/);
    assert.match(
      html,
      /function paintThreadChrome\([\s\S]*data-review-stream-prev-thread[\s\S]*\.disabled=/,
      "paintThreadChrome enables note nav only when threads exist",
    );
    assert.match(html, /\.review-stream-progress-btn:disabled\{/);
  });

  it("Ctrl+R refreshes live data without a full page reload", () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
    ];

    const html = renderVdiffHtml(manifest, undefined, { live: true });
    assert.match(
      html,
      /\(e\.ctrlKey\|\|e\.metaKey\)[\s\S]*e\.key==='r'[\s\S]*e\.preventDefault\(\);[\s\S]*refreshData\(false\)/,
      "Ctrl+R or Meta+R reloads /data in place so pagehide does not shut the server down",
    );
  });

  it("keeps sidebar file jumps on the existing review stream DOM", () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
      { kind: "file", path: "src/beta.ts", cl: "cl-b", action: "add" },
    ];

    const html = renderVdiffHtml(manifest);

    assert.match(html, /function updateActiveReviewStreamSelection\(\)/);
    assert.match(html, /jumpToReviewStreamFile\(f,el\);/);
    assert.match(html, /function jumpToReviewStreamFile\(f,link\)\{[\s\S]*updateActiveReviewStreamSelection\(\);[\s\S]*if\(!section\)\{[\s\S]*renderReviewStream\(\);/);
  });

  it("keeps the blame toggle in the continuous review stream", () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
      { kind: "file", path: "src/beta.ts", cl: "cl-b", action: "add" },
    ];

    const html = renderVdiffHtml(manifest);

    assert.match(
      html,
      /if\(activeFile&&!activeMergePath\)\{renderReviewStream\(\);\}/,
      "toggling blame rerenders the continuous review stream instead of switching to a single active-file pane",
    );
  });

  it("renders per-file blame data in continuous review stream sections", () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
      { kind: "file", path: "src/beta.ts", cl: "cl-b", action: "add" },
    ];

    const html = renderVdiffHtml(manifest);

    assert.match(
      html,
      /function renderReviewStreamSectionBody\(bodyEl,f\)\{[\s\S]*var blameData=[\s\S]*getCachedBlameData\(f\)[\s\S]*bodyEl\.appendChild\(renderUnified\(f,lang,blameData\)\);/,
      "each review stream file section renders its own old-side and target-side blame data in the gutter",
    );
  });

  it("keeps concurrent per-file blame requests independent", () => {
    const manifest: VdiffRecord[] = [
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
      { kind: "file", path: "src/beta.ts", cl: "cl-b", action: "add" },
    ];

    const html = renderVdiffHtml(manifest);

    assert.match(
      html,
      /var cacheKey=buildBlameCacheKey\(currentF,sig,side\);[\s\S]*reviewStreamBlameRequestIds\[cacheKey\]=token;[\s\S]*guardBlameResponse\(token,currentF,sig,sectionEl,cacheKey\)/,
      "review-stream blame requests should use a per-file and per-side request identity derived from the blame cache key",
    );
    assert.match(html, /ensureBlameSideForReviewStreamSection\(f,bodyEl,sectionEl,'target'\)/);
    assert.match(html, /if\(needsOldSideBlame\(f\)\)\{ensureBlameSideForReviewStreamSection\(f,bodyEl,sectionEl,'old'\);\}/);
  });

  it("exposes filename/path-context/stats helpers for review stream rows", () => {
    const file: VdiffRecord = {
      kind: "file",
      path: "src/nested/alpha.ts",
      cl: "cl-a",
      action: "edit",
      additions: 3,
      deletions: 1,
    };

    assert.equal(getReviewStreamFileName(file), "alpha.ts");
    assert.equal(getReviewStreamFilePathContext(file), "src/nested");
    assert.equal(getReviewStreamFileAdditions(file), 3);
    assert.equal(getReviewStreamFileDeletions(file), 1);
  });

  it("sorts review stream files by path before rendering", () => {
    const files = getReviewStreamFiles([
      { kind: "file", path: "src/zeta.ts", cl: "cl-b" },
      { kind: "file", path: "README.md", cl: "cl-a" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-b" },
    ]);

    assert.deepEqual(files.map((file) => String(file.path)), ["README.md", "src/alpha.ts", "src/zeta.ts"]);
  });

  it("synchronizes the sidebar and exposes each file lock in its own header", () => {
    const html = renderVdiffHtml([
      { kind: "meta", head: "HEAD" },
      { kind: "file", path: "src/alpha.ts", cl: "cl-a", action: "edit" },
      { kind: "file", path: "src/beta.ts", cl: "cl-a", action: "edit" },
    ]);

    assert.match(html, /function syncActiveReviewStreamFile\(\)/, "the review stream resolves the file at its viewport focus line");
    assert.match(html, /reviewScrollSyncPending/, "scroll events coalesce into one active-file update per frame");
    assert.match(html, /main\.addEventListener\('scroll',function\(\)\{[\s\S]*syncActiveReviewStreamFile\(\)/, "scrolling synchronizes the active file");
    assert.match(html, /#pane-content\{[^}]*overflow:\s*hidden/, "pane-content does not steal scroll from the review stream");
    assert.match(html, /\.review-stream-main\{[^}]*flex:\s*1/, "review-stream-main is the flex child that owns vertical scroll");
    assert.match(
      html,
      /function syncActiveReviewStreamFile\(\)\{[\s\S]*scrollIntoView\(/,
      "scroll-driven selection keeps the sidebar active row in view",
    );
    assert.match(html, /data-file-edit-lock/, "each file header owns its lock control");
    assert.match(html, /function renderFileEditLock\(f\)/, "file lock controls derive their state from the file record");
    assert.match(html, /btn\.addEventListener\('click'/, "file lock controls toggle their own file state");
    assert.match(html, /<svg[^>]*viewBox="0 0 16 16"/, "file locks use an SVG icon instead of CSS-drawn geometry");
    assert.doesNotMatch(html, /id="edit-lock"/, "the global lock is removed");
    assert.doesNotMatch(html, /id="pane-info"/, "the duplicate top filename is removed");
    assert.match(html, /\.review-stream-nav-pair\{[^}]*flex-shrink:0/, "navigation groups do not shrink into each other");
    assert.match(html, /\.review-stream-progress-btn\{[^}]*flex:0 0 28px/, "navigation buttons retain a fixed hit target");
    assert.match(html, /\.file-edit-lock\[data-edit-state="locked"\]\{[^}]*#d29922/, "locked editing has an amber state");
    assert.match(html, /\.file-edit-lock\[data-edit-state="unlocked"\]\{[^}]*#3fb950/, "unlocked editing has a green state");
    assert.match(html, /fileEditState\(f\)/, "read-only files retain a distinct lock state");
    assert.doesNotMatch(html, /\.review-stream-file-section\.active-file\{border-color:var\(--accent\)\}/, "the active file outline does not crop at the stream boundary");
  });
});
