import { test } from "node:test";
import assert from "node:assert/strict";
import { ReviewController } from "../../src/review/controller.js";
import { createReviewFileIdentifier } from "../../src/review/fileIndex.js";
import type { VdiffProviders } from "../../src/review/providers.js";

test("ReviewController preserves selection by stable file id across refresh reorder", async () => {
  let generation = 0;
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => {
      generation += 1;
      if (generation === 1) {
        return [
          { kind: "file", path: "a.txt", cl: "default" },
          { kind: "file", path: "b.txt", cl: "default" },
          { kind: "file", path: "c.txt", cl: "default" },
        ];
      }
      return [
        { kind: "file", path: "b.txt", cl: "default" },
        { kind: "file", path: "c.txt", cl: "default" },
        { kind: "file", path: "a.txt", cl: "default" },
      ];
    },
    getFile: undefined,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const controller = new ReviewController(providers);
  await controller.refresh();
  await controller.selectFileIndex(1);
  const before = controller.snapshot();
  assert.equal(before.selectedFileIndex, 1);
  assert.equal(before.selectedFileId, createReviewFileIdentifier({ kind: "file", path: "b.txt", cl: "default" }));
  assert.equal(controller.selectedFile()?.path, "b.txt");

  await controller.refresh();
  const after = controller.snapshot();
  assert.equal(after.selectedFileId, before.selectedFileId);
  assert.equal(controller.selectedFile()?.path, "b.txt");
  assert.equal(after.selectedFileIndex, 0);
});

test("ReviewController selectFileId jumps by stable id", async () => {
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => [
      { kind: "file", path: "a.txt", cl: "one" },
      { kind: "file", path: "a.txt", cl: "two" },
    ],
    getFile: undefined,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const controller = new ReviewController(providers);
  await controller.refresh();
  const target = createReviewFileIdentifier({ kind: "file", path: "a.txt", cl: "two" });
  await controller.selectFileId(target);
  const snap = controller.snapshot();
  assert.equal(snap.selectedFileId, target);
  assert.equal(controller.selectedFile()?.cl, "two");
  assert.equal(snap.selectedFileIndex, 1);
});

test("ReviewController clamps when selected id disappears after mutation", async () => {
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => [
      { kind: "file", path: "a.txt", cl: "default" },
      { kind: "file", path: "b.txt", cl: "default" },
    ],
    getFile: undefined,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const controller = new ReviewController(providers, async () => [
    { kind: "file", path: "a.txt", cl: "default" },
  ]);
  await controller.refresh();
  await controller.selectFileIndex(1);
  await controller.dispatch({ action: "drop", files: ["b.txt"] });
  const snap = controller.snapshot();
  assert.equal(controller.selectedFile()?.path, "a.txt");
  assert.equal(snap.selectedFileIndex, 0);
  assert.equal(snap.selectedFileId, createReviewFileIdentifier({ kind: "file", path: "a.txt", cl: "default" }));
});
