import { test } from "node:test";
import assert from "node:assert/strict";
import { createPerfSink, getActivePerf, runWithPerf } from "../../src/platform/perf.js";

test("getActivePerf returns undefined outside any scope", () => {
  assert.equal(getActivePerf(), undefined);
});

test("getActivePerf returns the active recorder within a scope", () => {
  const recorderA = createPerfSink({ enabled: true });
  assert.ok(recorderA, "an enabled perf sink is created");

  const result = runWithPerf(recorderA, () => getActivePerf());
  assert.equal(result, recorderA);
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
