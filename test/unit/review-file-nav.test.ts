import { test } from "node:test";
import assert from "node:assert/strict";
import { buildReviewFileIndex } from "../../src/review/fileIndex.js";
import {
  filterReviewFileIndex,
  formatReviewFileCompleteness,
  formatUnmodifiedGapLabel,
  reviewFileMatchesQuery,
  stepReviewFileSelection,
} from "../../src/review/fileNav.js";

const bundle = [
  { kind: "file", path: "src/alpha.ts", cl: "default", action: "edit" },
  { kind: "file", path: "src/beta.ts", cl: "feature", action: "add" },
  { kind: "file", path: "docs/readme.md", cl: "default", action: "edit" },
];

test("reviewFileMatchesQuery matches path name context and cl case-insensitively", () => {
  const index = buildReviewFileIndex(bundle);
  const alpha = index.files.find((f) => f.path.includes("alpha"));
  assert.ok(alpha);
  assert.equal(reviewFileMatchesQuery(alpha!, "ALPHA"), true);
  assert.equal(reviewFileMatchesQuery(alpha!, "src/"), true);
  assert.equal(reviewFileMatchesQuery(alpha!, "default"), true);
  assert.equal(reviewFileMatchesQuery(alpha!, "nope"), false);
  assert.equal(reviewFileMatchesQuery(alpha!, "   "), true);
});

test("filterReviewFileIndex keeps shared ordering and completeness total of full set", () => {
  const index = buildReviewFileIndex(bundle);
  const filtered = filterReviewFileIndex(index, "beta");
  assert.equal(filtered.files.length, 1);
  assert.equal(filtered.files[0]?.name, "beta.ts");
  assert.equal(filtered.total, index.total);
  assert.equal(filtered.visible, 1);
});

test("formatReviewFileCompleteness covers chrome and short styles", () => {
  assert.equal(formatReviewFileCompleteness(0, 0, "chrome"), "0 of 0 changed files");
  assert.equal(formatReviewFileCompleteness(2, 10, "chrome"), "2 of 10 changed files");
  assert.equal(formatReviewFileCompleteness(0, 0, "short"), "NO FILES");
  assert.equal(formatReviewFileCompleteness(3, 9, "short"), "FILE 3/9");
});

test("stepReviewFileSelection wraps within bounds", () => {
  assert.equal(stepReviewFileSelection(0, 3, 1), 1);
  assert.equal(stepReviewFileSelection(2, 3, 1), 0);
  assert.equal(stepReviewFileSelection(0, 3, -1), 2);
  assert.equal(stepReviewFileSelection(0, 0, 1), 0);
});

test("formatUnmodifiedGapLabel uses Hunk-style unmodified wording", () => {
  assert.equal(formatUnmodifiedGapLabel(1), "1 unmodified line");
  assert.equal(formatUnmodifiedGapLabel(12), "12 unmodified lines");
});
