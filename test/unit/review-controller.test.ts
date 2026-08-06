import { test } from "node:test";
import assert from "node:assert/strict";
import { ReviewController } from "../../src/review/controller.js";
import type { VdiffProviders } from "../../src/review/providers.js";
import type { VdiffRecord } from "../../src/review/records.js";

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

test("ReviewController ignores stale loads and refreshes through the action handler", async () => {
  const first = deferred<VdiffRecord[]>();
  const second = deferred<VdiffRecord[]>();
  let loads = 0;
  const providers: VdiffProviders = {
    getBundle: () => [],
    getManifest: () => (++loads === 1 ? first.promise : second.promise),
    getFile: undefined,
    getBlame: undefined,
    getSources: undefined,
    getSource: undefined,
  };
  const actions: unknown[] = [];
  const controller = new ReviewController(providers, async (action) => {
    actions.push(action);
    return [{ kind: "meta", head: "after-action" }];
  });

  const staleLoad = controller.refresh();
  const currentLoad = controller.refresh();
  second.resolve([{ kind: "meta", head: "current" }]);
  await currentLoad;
  first.resolve([{ kind: "meta", head: "stale" }]);
  await staleLoad;
  assert.equal(controller.snapshot().records[0]?.head, "current");

  await controller.dispatch({ action: "revert", files: ["a.txt"] });
  assert.deepEqual(actions, [{ action: "revert", files: ["a.txt"] }]);
  assert.equal(controller.snapshot().records[0]?.head, "after-action");
});
