import { test } from "node:test";
import assert from "node:assert/strict";
import { ReviewController } from "../../src/review/controller.js";
import type { VdiffProviders } from "../../src/review/providers.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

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
  let dispatchComplete = false;
  let finishLoaded!: () => void;
  const loaded = new Promise<void>((resolve) => {
    finishLoaded = resolve;
  });
  const unsubscribe = controller.subscribe((snapshot) => {
    const selected = snapshot.records.find((record) => record.kind === "file" && record.path === "b.txt");
    if (dispatchComplete && selected?.diff === "diff b.txt") {
      finishLoaded();
    }
  });
  await controller.dispatch({ action: "revert", files: ["b.txt"] });
  dispatchComplete = true;
  if (controller.selectedRecord()?.diff === "diff b.txt") {
    finishLoaded();
  }
  await loaded;
  unsubscribe();

  assert.deepEqual(requested, ["a.txt", "b.txt", "b.txt"]);
  assert.equal(controller.selectedRecord()?.diff, "diff b.txt");
});

test("ReviewController publishes file selection before its detail request completes", async () => {
  let resolveDetails!: (records: Array<{ kind: "file"; path: string; cl: string; diff: string }>) => void;
  const details = new Promise<Array<{ kind: "file"; path: string; cl: string; diff: string }>>((resolve) => {
    resolveDetails = resolve;
  });
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => [
      { kind: "file", path: "a.txt", cl: "default", diff: "diff a.txt" },
      { kind: "file", path: "b.txt", cl: "default" },
    ],
    getFile: (path) => path === "a.txt"
      ? [{ kind: "file", path, cl: "default", diff: "diff a.txt" }]
      : details,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const controller = new ReviewController(providers);
  await controller.refresh();
  const selectedIndices: number[] = [];
  let finishLoaded!: () => void;
  const loaded = new Promise<void>((resolve) => {
    finishLoaded = resolve;
  });
  const unsubscribe = controller.subscribe((snapshot) => {
    selectedIndices.push(snapshot.selectedFileIndex);
    if (snapshot.records.some((record) => record.kind === "file" && record.path === "b.txt" && record.diff === "diff b.txt")) {
      finishLoaded();
    }
  });

  const selection = controller.selectFileIndex(1);
  const publishedBeforeDetails = selectedIndices.at(-1) === 1;
  resolveDetails([{ kind: "file", path: "b.txt", cl: "default", diff: "diff b.txt" }]);
  await selection;
  await loaded;
  unsubscribe();

  assert.equal(publishedBeforeDetails, true);
});

test("ReviewController publishes the manifest before its initial detail request completes", async () => {
  let startDetails!: () => void;
  const detailsStarted = new Promise<void>((resolve) => {
    startDetails = resolve;
  });
  let resolveDetails!: (records: Array<{ kind: "file"; path: string; cl: string; diff: string }>) => void;
  const details = new Promise<Array<{ kind: "file"; path: string; cl: string; diff: string }>>((resolve) => {
    resolveDetails = resolve;
  });
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => [{ kind: "file", path: "a.txt", cl: "default" }],
    getFile: () => {
      startDetails();
      return details;
    },
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const controller = new ReviewController(providers);
  const snapshots: string[][] = [];
  const unsubscribe = controller.subscribe((snapshot) => {
    snapshots.push(snapshot.records.flatMap((record) =>
      record.kind === "file" && isRuntimeString(record.path) ? [record.path] : []
    ));
  });

  const refresh = controller.refresh();
  await detailsStarted;
  const publishedBeforeDetails = snapshots.some((paths) => paths.includes("a.txt"));
  resolveDetails([{ kind: "file", path: "a.txt", cl: "default", diff: "diff a.txt" }]);
  await refresh;
  unsubscribe();

  assert.equal(publishedBeforeDetails, true);
});

test("ReviewController publishes mutation results before their detail request completes", async () => {
  let startDetails!: () => void;
  const detailsStarted = new Promise<void>((resolve) => {
    startDetails = resolve;
  });
  let resolveDetails!: (records: Array<{ kind: "file"; path: string; cl: string; diff: string }>) => void;
  const details = new Promise<Array<{ kind: "file"; path: string; cl: string; diff: string }>>((resolve) => {
    resolveDetails = resolve;
  });
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => [{ kind: "file", path: "a.txt", cl: "default", diff: "diff a.txt" }],
    getFile: (path) => {
      if (path === "a.txt") {
        return [{ kind: "file", path, cl: "default", diff: "diff a.txt" }];
      }
      startDetails();
      return details;
    },
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const controller = new ReviewController(providers, async () => [
    { kind: "file", path: "b.txt", cl: "default" },
  ]);
  await controller.refresh();
  const snapshots: string[][] = [];
  const unsubscribe = controller.subscribe((snapshot) => {
    snapshots.push(snapshot.records.flatMap((record) =>
      record.kind === "file" && isRuntimeString(record.path) ? [record.path] : []
    ));
  });

  const dispatch = controller.dispatch({ action: "revert", files: ["a.txt"] });
  await detailsStarted;
  const publishedBeforeDetails = snapshots.some((paths) => paths.includes("b.txt"));
  resolveDetails([{ kind: "file", path: "b.txt", cl: "default", diff: "diff b.txt" }]);
  await dispatch;
  unsubscribe();

  assert.equal(publishedBeforeDetails, true);
});
