import { test } from "node:test";
import assert from "node:assert/strict";
import { buildReviewFileIndex } from "../../src/review/fileIndex.js";
import {
  buildReviewPathTree,
  filterReviewPathTree,
  flattenReviewPathTree,
  type ReviewPathTreeDir,
} from "../../src/review/fileTree.js";

const bundle = [
  { kind: "file", path: "src/a.ts", cl: "default", action: "edit", additions: 2, deletions: 1 },
  { kind: "file", path: "src/util/b.ts", cl: "default", action: "add", additions: 5, deletions: 0 },
  { kind: "file", path: "docs/readme.md", cl: "feature", action: "edit", additions: 1, deletions: 1 },
  { kind: "file", path: "src/a.ts", cl: "feature", action: "edit", additions: 3, deletions: 0 },
];

test("buildReviewPathTree nests path segments and keeps CL on leaves", () => {
  const index = buildReviewFileIndex(bundle);
  const root = buildReviewPathTree(index.files);
  assert.equal(root.kind, "dir");
  assert.equal(root.name, "");
  assert.equal(root.fileCount, 4);
  assert.equal(root.additions, 11);
  assert.equal(root.deletions, 2);

  const names = root.children.map((child) => child.name).sort();
  assert.deepEqual(names, ["docs", "src"]);

  const src = /* SAFETY: asserted as ReviewPathTreeDir. */ root.children.find((child) => child.name === "src") as ReviewPathTreeDir;
  assert.equal(src.kind, "dir");
  assert.equal(src.fileCount, 3);

  const leaves = flattenReviewPathTree(root, { expandAll: true }).filter((row) => row.kind === "file");
  assert.equal(leaves.length, 4);
  const dual = leaves.filter((row) => row.kind === "file" && row.entry.path === "src/a.ts");
  assert.equal(dual.length, 2);
  assert.deepEqual(new Set(dual.map((row) => (row.kind === "file" ? row.entry.cl : ""))), new Set(["default", "feature"]));
});

test("filterReviewPathTree drops empty dirs and keeps completeness via visible leaves", () => {
  const index = buildReviewFileIndex(bundle);
  const root = buildReviewPathTree(index.files);
  const filtered = filterReviewPathTree(root, "readme");
  assert.equal(filtered.fileCount, 1);
  const flat = flattenReviewPathTree(filtered, { expandAll: true });
  assert.equal(flat.filter((row) => row.kind === "file").length, 1);
  assert.equal(flat.some((row) => row.kind === "dir" && row.path === "docs"), true);
  assert.equal(flat.some((row) => row.kind === "dir" && row.path === "src"), false);
});

test("buildReviewPathTree sorts siblings by name across files and dirs", () => {
  const index = buildReviewFileIndex([
    { kind: "file", path: "src/z.ts", cl: "default", action: "edit" },
    { kind: "file", path: "README.md", cl: "default", action: "edit" },
  ]);
  const root = buildReviewPathTree(index.files);
  assert.deepEqual(
    root.children.map((child) => child.name),
    ["README.md", "src"],
  );
});

test("flattenReviewPathTree respects collapsed directories", () => {
  const index = buildReviewFileIndex(bundle);
  const root = buildReviewPathTree(index.files);
  const expanded = new Set<string>([""]);
  const flat = flattenReviewPathTree(root, { expandedPaths: expanded });
  // Root children only: docs + src dirs, no nested files while dirs collapsed.
  assert.ok(flat.every((row) => row.depth === 0));
  assert.equal(flat.filter((row) => row.kind === "dir").length, 2);
  assert.equal(flat.filter((row) => row.kind === "file").length, 0);
});
