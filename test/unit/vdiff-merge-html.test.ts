// Unit coverage for the vdiff 3-way merge RENDERER. The conflict data + write
// contract is proven end-to-end in test/e2e/scenarios/vdiff-merge.test.ts; this
// asserts that renderVdiffHtml ships the merge surface and embeds the merge
// bundle, so a kind:"merge" record is rendered as ref-headed panes with per-chunk
// Accept actions wired to the single applyResolution funnel (resolveTakeChunk /
// resolveTakeRef), and an offline export degrades to the equivalent CLI command.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { renderVdiffHtml, type VdiffRecord } from "../../src/vdiff/html.js";

function mergeBundle(): VdiffRecord[] {
  return [
    { kind: "meta", head: "abc123" },
    {
      kind: "merge",
      path: "src/foo.ts",
      cl: ["default"],
      currentRef: "feature-x",
      currentName: "stream feature-x",
      otherRef: "origin/shared",
      otherName: "origin/shared",
      base: "orig\n",
      current: "STREAM\n",
      other: "REMOTE\n",
      result: "<<<<<<< feature-x\nSTREAM\n=======\nREMOTE\n>>>>>>> origin/shared\n",
      total: 2,
      unresolved: 1,
    },
    {
      kind: "mergeChunk",
      path: "src/foo.ts",
      chunk: "chunk-aaa",
      ordinal: 0,
      currentRef: "feature-x",
      otherRef: "origin/shared",
      base: "orig\n",
      current: "STREAM\n",
      other: "REMOTE\n",
      status: "unresolved",
      accepted: null,
    },
    {
      kind: "mergeChunk",
      path: "src/foo.ts",
      chunk: "chunk-bbb",
      ordinal: 1,
      currentRef: "feature-x",
      otherRef: "origin/shared",
      base: "two\n",
      current: "TWO-STREAM\n",
      other: "TWO-REMOTE\n",
      status: "resolved",
      accepted: "origin/shared",
    },
  ];
}

describe("vdiff / merge renderer", () => {
  it("embeds the merge bundle so the client has the conflict data", () => {
    const html = renderVdiffHtml(mergeBundle());
    assert.match(html, /"kind":"merge"/, "the merge header is embedded for the client");
    assert.match(html, /"kind":"mergeChunk"/, "the per-chunk records are embedded");
    assert.match(html, /chunk-aaa/, "a chunk id reaches the client");
    // Sides are named by ref identity, the names the panes are headed by.
    assert.match(html, /feature-x/, "the current side ref identity is present");
    assert.match(html, /origin\/shared/, "the other side ref identity is present");
  });

  it("ships the 3-pane merge surface and a Conflicts section", () => {
    const html = renderVdiffHtml(mergeBundle());
    assert.match(html, /Conflicts/, "the sidebar gains a Conflicts section");
    assert.match(html, /data-merge-file/, "conflict files are listed as selectable rows");
    assert.match(html, /merge-wrap/, "the merge view container renders");
    assert.match(html, /merge-sides/, "the base/current/other 3-pane grid renders");
    assert.match(html, /merge-result/, "a result pane renders");
    assert.match(html, /data-accept-ref/, "per-chunk Accept controls carry the side ref");
  });

  it("wires Accept controls to the single applyResolution funnel actions", () => {
    const html = renderVdiffHtml(mergeBundle());
    assert.match(html, /resolveTakeChunk/, "per-chunk accept posts the resolveTakeChunk action");
    assert.match(html, /resolveTakeRef/, "whole-file accept posts the resolveTakeRef action");
  });

  it("degrades an offline export to the equivalent sd resolve command", () => {
    const html = renderVdiffHtml(mergeBundle());
    assert.match(html, /sd resolve /, "offline mode copies a CLI resolve command");
    assert.match(html, /--chunk /, "the per-chunk offline command names the chunk");
    assert.match(html, /--accept /, "the offline command names the accepted side ref");
  });
});
