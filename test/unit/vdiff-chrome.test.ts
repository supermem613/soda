// Unit coverage for the vdiff CHROME: the sidebar header (#3 path + branch/stream),
// full file head/tail rendering (#2), and the lazy manifest/per-file boot (#1).
// These assert the renderer artifact (renderVdiffHtml) and the pure helpers it
// ships, in the same string/contract style as the other vdiff renderer tests.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { renderVdiffHtml, type VdiffRecord } from "../../src/vdiff/html.js";
import { fullContextUnifiedDiff, inflateUnifiedDiffToFullContext } from "../../src/vdiff/expandDiff.js";
import { manifestFileRecords } from "../../src/vdiff/bundle.js";
import type { PendingState } from "../../src/domain/types.js";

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

  it("renders the repo path and branch/stream from the meta record", () => {
    const html = renderVdiffHtml(fileBundle());
    assert.match(html, /id="ws-path"/, "a path element heads the sidebar");
    assert.match(html, /id="ws-ref"/, "a branch/stream element heads the sidebar");
    assert.match(html, /meta\.root/, "the path is populated from meta.root");
    assert.match(html, /meta\.branch/, "the branch is populated from meta.branch");
    assert.match(html, /meta\.stream/, "the stream is populated from meta.stream");
  });
});

describe("vdiff / full file context", () => {
  function bigFile(): { oldText: string; newText: string } {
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
});

describe("vdiff / lazy file loading", () => {
  it("ships a per-file fetch path so file bodies load on demand", () => {
    const html = renderVdiffHtml([{ kind: "meta", head: "h", root: "/r", branch: "main", stream: "default" }]);
    assert.match(html, /liveFileUrl/, "the client computes a per-file URL");
    assert.match(html, /'\/file'/, "the client targets the /file route");
    assert.match(html, /loadFileBody/, "the client lazily loads a file body on selection");
  });

  it("projects pending changelists to lightweight file rows with no content", () => {
    const pending: PendingState = {
      version: 1,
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
      assert.ok(typeof rec.path === "string" && rec.path, "carries a path");
      assert.ok(rec.cl === "default" || rec.cl === "feature", "carries the owning changelist");
      assert.ok(!("diff" in rec) && !("oldContent" in rec) && !("newContent" in rec), "carries no heavy diff or content fields");
    }
    // The default changelist sorts last, matching the full bundle enumeration.
    assert.equal(recs[recs.length - 1].cl, "default");
  });
});
