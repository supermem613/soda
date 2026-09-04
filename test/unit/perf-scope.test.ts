import { test } from "node:test";
import assert from "node:assert/strict";
import { AsyncLocalStorage } from "node:async_hooks";
import {
  createPerfSink,
  getActivePerf,
  runWithExclusiveProcessPerf,
  runWithPerf,
} from "../../src/platform/perf.js";

test("getActivePerf returns undefined outside any scope", () => {
  assert.equal(getActivePerf(), undefined);
});

test("nested scopes isolate the active recorder", () => {
  const recorderA = createPerfSink({ enabled: true });
  const recorderB = createPerfSink({ enabled: true });
  assert.ok(recorderA, "recorderA is created");
  assert.ok(recorderB, "recorderB is created");

  let outerValue: ReturnType<typeof createPerfSink> | undefined;
  let innerValue: ReturnType<typeof createPerfSink> | undefined;
  let afterInnerValue: ReturnType<typeof createPerfSink> | undefined;

  runWithPerf(recorderA, () => {
    outerValue = getActivePerf();
    runWithPerf(recorderB, () => {
      innerValue = getActivePerf();
    });
    afterInnerValue = getActivePerf();
  });

  assert.equal(outerValue, recorderA);
  assert.equal(innerValue, recorderB);
  assert.equal(afterInnerValue, recorderA);
});

test("concurrent distinct scopes isolate the active recorder", async () => {
  const recorderA = createPerfSink({ enabled: true });
  const recorderB = createPerfSink({ enabled: true });
  assert.ok(recorderA, "recorderA is created");
  assert.ok(recorderB, "recorderB is created");

  let arrivals = 0;
  let releaseBoth!: () => void;
  const bothActive = new Promise<void>((resolve) => {
    releaseBoth = resolve;
  });

  const readActive = (recorder: NonNullable<ReturnType<typeof createPerfSink>>) =>
    runWithPerf(recorder, async () => {
      arrivals += 1;
      if (arrivals === 2) {
        releaseBoth();
      }
      await bothActive;
      return getActivePerf();
    });

  const activeA = readActive(recorderA);
  const activeB = readActive(recorderB);
  assert.deepEqual(await Promise.all([activeA, activeB]), [recorderA, recorderB]);
  assert.equal(getActivePerf(), undefined);
});

test("runWithPerf restores the active scope after throws and rejections", async () => {
  const recorder = createPerfSink({ enabled: true });
  assert.ok(recorder, "recorder is created");

  const synchronousError = new Error("synchronous failure");
  assert.throws(
    () =>
      runWithPerf(recorder, () => {
        throw synchronousError;
      }),
    synchronousError,
  );
  assert.equal(getActivePerf(), undefined);

  const asynchronousError = new Error("asynchronous failure");
  await assert.rejects(
    runWithPerf(recorder, async () => {
      throw asynchronousError;
    }),
    asynchronousError,
  );
  assert.equal(getActivePerf(), undefined);
});

test("exclusive disabled and traced scopes avoid AsyncLocalStorage lookups", () => {
  const recorder = createPerfSink({ enabled: true });
  assert.ok(recorder, "recorder is created");

  const originalGetStore = AsyncLocalStorage.prototype.getStore;
  let getStoreCalls = 0;
  AsyncLocalStorage.prototype.getStore = function patchedGetStore<T>(
    this: AsyncLocalStorage<T>,
  ): T | undefined {
    getStoreCalls += 1;
    return originalGetStore.call(this);
  };

  try {
    runWithExclusiveProcessPerf(undefined, () => {
      assert.equal(getActivePerf(), undefined);
    });
    runWithExclusiveProcessPerf(recorder, () => {
      assert.equal(getActivePerf(), recorder);
    });
  } finally {
    AsyncLocalStorage.prototype.getStore = originalGetStore;
  }

  assert.equal(getStoreCalls, 0);
});

test("ordinary scopes retain AsyncLocalStorage isolation", async () => {
  const recorderA = createPerfSink({ enabled: true });
  const recorderB = createPerfSink({ enabled: true });
  assert.ok(recorderA, "recorderA is created");
  assert.ok(recorderB, "recorderB is created");

  await runWithPerf(recorderA, async () => {
    assert.equal(getActivePerf(), recorderA);
    await Promise.resolve();
    assert.equal(getActivePerf(), recorderA);

    await runWithPerf(recorderB, async () => {
      assert.equal(getActivePerf(), recorderB);
      await Promise.resolve();
      assert.equal(getActivePerf(), recorderB);
    });

    assert.equal(getActivePerf(), recorderA);
  });

  assert.equal(getActivePerf(), undefined);
});

test("unrelated async work outside an ordinary scope remains disabled", async () => {
  const recorder = createPerfSink({ enabled: true });
  assert.ok(recorder, "recorder is created");

  const outside = Promise.resolve().then(() => getActivePerf());
  await runWithPerf(recorder, async () => {
    assert.equal(getActivePerf(), recorder);
    await Promise.resolve();
  });

  assert.equal(await outside, undefined);
});

test("exclusive cache remains active until an asynchronous command settles", async () => {
  const recorder = createPerfSink({ enabled: true });
  assert.ok(recorder, "recorder is created");
  let resolveCommand: (() => void) | undefined;

  const command = runWithExclusiveProcessPerf(
    recorder,
    () =>
      new Promise<void>((resolve) => {
        resolveCommand = resolve;
        assert.equal(getActivePerf(), recorder);
      }),
  );

  assert.equal(getActivePerf(), recorder);
  assert.ok(resolveCommand, "command resolver is captured");
  resolveCommand();
  await command;
  assert.equal(getActivePerf(), undefined);
});

test("exclusive cache clears after resolve, rejection, and synchronous throw", async () => {
  const recorder = createPerfSink({ enabled: true });
  assert.ok(recorder, "recorder is created");

  await runWithExclusiveProcessPerf(recorder, async () => {
    assert.equal(getActivePerf(), recorder);
  });
  assert.equal(getActivePerf(), undefined);

  await assert.rejects(
    runWithExclusiveProcessPerf(recorder, async () => {
      assert.equal(getActivePerf(), recorder);
      throw new Error("rejected command");
    }),
    /rejected command/,
  );
  assert.equal(getActivePerf(), undefined);

  assert.throws(
    () =>
      runWithExclusiveProcessPerf(recorder, () => {
        assert.equal(getActivePerf(), recorder);
        throw new Error("thrown command");
      }),
    /thrown command/,
  );
  assert.equal(getActivePerf(), undefined);
});

test("exclusive cache rejects overlapping use and restores the disabled state", async () => {
  const recorder = createPerfSink({ enabled: true });
  assert.ok(recorder, "recorder is created");
  let resolveCommand: (() => void) | undefined;

  const command = runWithExclusiveProcessPerf(
    recorder,
    () =>
      new Promise<void>((resolve) => {
        resolveCommand = resolve;
      }),
  );

  assert.throws(
    () => runWithExclusiveProcessPerf(undefined, () => undefined),
    /exclusive process perf cache is already active/,
  );
  assert.equal(getActivePerf(), recorder);

  assert.ok(resolveCommand, "command resolver is captured");
  resolveCommand();
  await command;
  assert.equal(getActivePerf(), undefined);
});
