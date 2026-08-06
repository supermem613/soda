import { test } from "node:test";
import assert from "node:assert/strict";
import { renderReviewFrame } from "../../src/tdiff/frame.js";

test("tdiff keeps the selected record visible in a short viewport", () => {
  const frame = renderReviewFrame([
    { kind: "file", path: "a.txt", diff: "a1\na2\na3\na4" },
    { kind: "file", path: "b.txt", diff: "b1\nb2" },
  ], { width: 40, height: 5, selectedFileIndex: 1 });

  assert.match(frame.lines.join("\n"), /b\.txt\s+EDIT/);
});
