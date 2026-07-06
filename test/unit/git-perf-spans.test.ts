import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { runGitRaw } from "../../src/platform/proc.js";
import { createPerfSink, runWithPerf } from "../../src/platform/perf.js";

describe("git perf spans", () => {
  it("records git spans for backend-backed git calls and skips -c config pairs in the verb", () => {
    const recorder = createPerfSink({ enabled: true });
    assert.ok(recorder);
    if (!recorder) {
      throw new Error("expected perf recorder");
    }

    runWithPerf(recorder, () => {
      runGitRaw(["status"], { cwd: process.cwd() });
      runGitRaw(["-c", "user.name=x", "status"], { cwd: process.cwd() });
    });

    const phases = recorder.toJSON().phases;
    assert.equal(phases.filter((phase) => phase.name === "git:status").length, 2);
    assert.ok(!phases.some((phase) => phase.name === "git:-c"));
  });

  it("does not record anything when no perf scope is active", () => {
    const recorder = createPerfSink({ enabled: true });
    assert.ok(recorder);
    if (!recorder) {
      throw new Error("expected perf recorder");
    }

    const result = runGitRaw(["status"], { cwd: process.cwd() });

    assert.equal(typeof result.status, "number");
    assert.equal(recorder.toJSON().phases.length, 0);
  });
});
