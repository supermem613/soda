import { after, before, describe, it } from "node:test";
import assert from "node:assert/strict";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runGitRaw } from "../../src/platform/proc.js";
import { createPerfSink, runWithPerf } from "../../src/platform/perf.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

describe("git perf spans", () => {
  let gitPerfCwd = "";

  before(async () => {
    gitPerfCwd = await mkdtemp(join(tmpdir(), "soda-git-perf-"));
  });

  after(async () => {
    await rm(gitPerfCwd, { recursive: true, force: true });
  });

  it("records git spans for backend-backed git calls and skips -c config pairs in the verb", () => {
    const recorder = createPerfSink({ enabled: true });
    assert.ok(recorder);
    if (!recorder) {
      throw new Error("expected perf recorder");
    }

    runWithPerf(recorder, () => {
      runGitRaw(["status"], { cwd: gitPerfCwd });
      runGitRaw(["-c", "user.name=x", "status"], { cwd: gitPerfCwd });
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

    const result = runGitRaw(["status"], { cwd: gitPerfCwd });

    assert.equal(runtimeTypeName(result.status), "number");
    assert.equal(recorder.toJSON().phases.length, 0);
  });
});
