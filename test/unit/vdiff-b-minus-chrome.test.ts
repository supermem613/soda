import { test } from "node:test";
import assert from "node:assert/strict";
import { renderVdiffHtml } from "../../src/vdiff/html.js";

test("vdiff html ships B-minus search completeness and gap wording hooks", () => {
  const html = renderVdiffHtml([
    { kind: "meta", head: "abc123" },
    { kind: "file", path: "src/a.ts", cl: "default", action: "edit", diff: "@@ -1 +1 @@\n-old\n+new\n" },
  ], "review", { live: true });
  assert.match(html, /data-file-search/);
  assert.match(html, /data-review-completeness/);
  assert.match(html, /placeholder="Search files"/);
  assert.match(html, /formatUnmodifiedGapLabel/);
  assert.match(html, /navigateReviewStreamFile\(1\)/);
  assert.match(html, /e\.key==='j'/);
  assert.match(html, /data-tree-dir/);
  assert.match(html, /buildClientPathTree/);
  assert.match(html, /data-live-toggle/);
  assert.match(html, /data-live-status/);
  assert.match(html, /setLiveEnabled/);
  assert.match(html, /liveRevision/);
});
