import { test } from "node:test";
import assert from "node:assert/strict";
import {
  buildReviewFileIndex,
  createReviewFileIdentifier,
  getReviewFileAction,
  getReviewFileAdditions,
  getReviewFileCl,
  getReviewFileDeletions,
  getReviewFileName,
  getReviewFilePath,
  getReviewFilePathContext,
  getReviewFiles,
} from "../../src/review/fileIndex.js";
import type { VdiffRecord } from "../../src/review/records.js";

const windowsPath = ["src", "beta.ts"].join(String.fromCharCode(92));
const bundle: VdiffRecord[] = [
  { kind: "meta", head: "HEAD" },
  { kind: "file", path: windowsPath, cl: "cl-b", action: "add", additions: 3 },
  { kind: "file", path: "src/alpha.ts", cl: "", action: "edit", stats: { additions: 1, deletions: 2 } },
  { kind: "file", path: "src/alpha.ts", cl: "cl-z", action: "delete", deletions: 4 },
  { kind: "merge", path: "src/conflict.ts", cl: ["a"], unresolved: 1 },
];

test("getReviewFiles returns only file records sorted by normalized path then cl", () => {
  const files = getReviewFiles(bundle);
  assert.deepEqual(
    files.map((file) => ({ path: getReviewFilePath(file), cl: getReviewFileCl(file) })),
    [
      { path: "src/alpha.ts", cl: "cl-z" },
      { path: "src/alpha.ts", cl: "default" },
      { path: windowsPath, cl: "cl-b" },
    ],
  );
});

test("createReviewFileIdentifier is stable cl plus path", () => {
  const file = getReviewFiles(bundle)[0]!;
  assert.equal(createReviewFileIdentifier(file), "cl-z\nsrc/alpha.ts");
});

test("buildReviewFileIndex exposes dual-consumer entries with stats and completeness", () => {
  const index = buildReviewFileIndex(bundle);
  assert.equal(index.total, 3);
  assert.equal(index.files.length, 3);
  assert.deepEqual(index.files[0], {
    id: "cl-z\nsrc/alpha.ts",
    path: "src/alpha.ts",
    cl: "cl-z",
    action: "delete",
    name: "alpha.ts",
    pathContext: "src",
    additions: null,
    deletions: 4,
  });
  assert.equal(index.files[1]?.id, "default\nsrc/alpha.ts");
  assert.equal(index.files[1]?.additions, 1);
  assert.equal(index.files[1]?.deletions, 2);
  assert.equal(index.files[2]?.name, "beta.ts");
  assert.equal(index.files[2]?.pathContext, "src");
  assert.equal(index.files[2]?.additions, 3);
  assert.equal(getReviewFileName(/* SAFETY: asserted as VdiffRecord. */ bundle[2] as VdiffRecord), "alpha.ts");
  assert.equal(getReviewFilePathContext(/* SAFETY: asserted as VdiffRecord. */ bundle[2] as VdiffRecord), "src");
  assert.equal(getReviewFileAction(/* SAFETY: asserted as VdiffRecord. */ bundle[2] as VdiffRecord), "edit");
  assert.equal(getReviewFileAdditions(/* SAFETY: asserted as VdiffRecord. */ bundle[2] as VdiffRecord), 1);
  assert.equal(getReviewFileDeletions(/* SAFETY: asserted as VdiffRecord. */ bundle[3] as VdiffRecord), 4);
});
