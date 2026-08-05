import { test } from "node:test";
import assert from "node:assert/strict";
import { ReviewController } from "../../src/review/controller.js";
import type { VdiffProviders } from "../../src/review/providers.js";

test("ReviewController prefetches after refresh, navigation, and mutation", async () => {
  const requested: string[] = [];
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => [
      { kind: "file", path: "a.txt", cl: "default" },
      { kind: "file", path: "b.txt", cl: "default" },
    ],
    getFile: async (path) => {
      requested.push(path);
      return [{ kind: "file", path, cl: "default", diff: `diff ${path}` }];
    },
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const controller = new ReviewController(providers, async () => [
    { kind: "file", path: "b.txt", cl: "default" },
  ]);

  await controller.refresh();
  await controller.selectNextFile(1);
  await controller.dispatch({ action: "revert", files: ["b.txt"] });

  assert.deepEqual(requested, ["a.txt", "b.txt", "b.txt"]);
  assert.equal(controller.selectedRecord()?.diff, "diff b.txt");
});
