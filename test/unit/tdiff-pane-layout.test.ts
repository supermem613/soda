import { test } from "node:test";
import assert from "node:assert/strict";
import { renderReviewFrame } from "../../src/tdiff/frame.js";

test("tdiff renders a vdiff-like sidebar and split selected-file pane", () => {
  const frame = renderReviewFrame([
    { kind: "meta", head: "abc123" },
    {
      kind: "file",
      path: "src/a.ts",
      action: "edit",
      cl: "default",
      additions: 1,
      deletions: 1,
      diff: "@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three",
    },
    { kind: "file", path: "src/b.ts", action: "add", cl: "next", additions: 2, deletions: 0 },
  ], { width: 120, height: 18, selectedFileIndex: 0 });

  const text = frame.lines.join("\n");
  assert.match(text, /FILES \(2\)/);
  assert.match(text, /src\//);
  assert.match(text, />\s+M\s+a\.ts/);
  assert.match(text, /\s+A\s+b\.ts/);
  assert.match(text, /src\/a\.ts\s+EDIT\s+\+1 -1/);
  assert.match(text, /ORIGINAL\s+│\s+MODIFIED/);
  assert.match(text, /two\s+│.*TWO/);
  assert.ok(frame.rows.some((row) => row.some((segment) => segment.style === "sidebar-selected")));
  assert.ok(frame.rows.some((row) => row.some((segment) => segment.style === "delete")));
  assert.ok(frame.rows.some((row) => row.some((segment) => segment.style === "add")));
});
