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

    assert.match(html, /data-review-stream-next-file/);
    assert.match(html, /data-review-stream-prev-file/);
    assert.match(html, /data-review-stream-next-hunk/);
    assert.match(html, /data-review-stream-prev-hunk/);
    assert.match(html, /aria-label="Previous file"[^>]*>↑/);
    assert.match(html, /aria-label="Next file"[^>]*>↓/);
    assert.match(html, /aria-label="Previous hunk"[^>]*>←/);
    assert.match(html, /aria-label="Next hunk"[^>]*>→/);
    assert.doesNotMatch(html, /Loading later files in background/);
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
});
