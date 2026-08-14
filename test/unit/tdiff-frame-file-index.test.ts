import { test } from "node:test";
import assert from "node:assert/strict";
import { createReviewFileIdentifier } from "../../src/review/fileIndex.js";
import { ReviewController } from "../../src/review/controller.js";
import type { VdiffProviders } from "../../src/review/providers.js";
import { renderReviewFrame } from "../../src/tdiff/frame.js";

test("tdiff sidebar orders files by shared path then cl index", () => {
  const frame = renderReviewFrame([
    { kind: "file", path: "z.txt", cl: "default", diff: "z" },
    { kind: "file", path: "a.txt", cl: "two", diff: "a2" },
    { kind: "file", path: "a.txt", cl: "one", diff: "a1" },
  ], { width: 100, height: 12, selectedFileIndex: 0 });
  const text = frame.lines.join("\n");
  const one = text.indexOf("a.txt");
  const two = text.indexOf("a.txt", one + 1);
  const zee = text.indexOf("z.txt");
  assert.ok(one >= 0 && two > one && zee > two);
  assert.match(text, /FILE 1\/3/);
});

test("tdiff frame selects by stable file id when provided", () => {
  const id = createReviewFileIdentifier({ kind: "file", path: "z.txt", cl: "default" });
  const frame = renderReviewFrame([
    { kind: "file", path: "a.txt", cl: "default", diff: "a1\na2" },
    { kind: "file", path: "z.txt", cl: "default", diff: "z1\nz2" },
  ], { width: 80, height: 10, selectedFileIndex: 0, selectedFileId: id });
  const text = frame.lines.join("\n");
  assert.match(text, /FILE 2\/2/);
  assert.match(text, /z\.txt\s+EDIT/);
});

test("ReviewController file nav follows shared path+cl order", async () => {
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => [
      { kind: "file", path: "z.txt", cl: "default" },
      { kind: "file", path: "a.txt", cl: "default" },
    ],
    getFile: undefined,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const controller = new ReviewController(providers);
  await controller.refresh();
  assert.equal(controller.selectedFile()?.path, "a.txt");
  await controller.selectNextFile(1);
  assert.equal(controller.selectedFile()?.path, "z.txt");
  await controller.selectFileIndex(0);
  assert.equal(controller.selectedFile()?.path, "a.txt");
});
