import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { renderVdiffHtml, type VdiffRecord } from "../../src/vdiff/html.js";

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
});
