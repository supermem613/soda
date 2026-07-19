import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { execFileSync } from "node:child_process";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { runGitRaw } from "../../../src/platform/proc.js";
import { createPerfSink, runWithPerf } from "../../../src/platform/perf.js";

// A trusted git operation must resolve the trusted hooks path exactly once.
// It used to resolve twice, once to build the `-c` prefix and once to build
// the env, so every integrated-repo git call spawned a redundant second
// `git config --get --local core.hooksPath` subprocess. realGitRun now resolves
// once and shares the value. The "git-hooks-path" span is recorded once per
// resolution, so counting spans pins the one-resolution-per-operation ratio and
// fails loudly if a second resolution is reintroduced. Runs under the
// production PAL so runGitRaw drives the real subprocess backend.
describe("trusted git resolves the hooks path once per operation", () => {
  it("resolves the trusted hooks path exactly once for a single git operation", () => {
    const repo = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-hooks-once-")));
    try {
      execFileSync("git", ["init", "-q"], { cwd: repo });

      const recorder = createPerfSink({ enabled: true });
      if (!recorder) {
        throw new Error("expected perf recorder");
      }
      runWithPerf(recorder, () => {
        runGitRaw(["status", "--porcelain"], { cwd: repo });
      });
      const singleOpResolutions = recorder
        .toJSON()
        .phases.filter((phase) => phase.name === "git-hooks-path").length;
      assert.equal(singleOpResolutions, 1, "one git operation must resolve the trusted hooks path exactly once");

      const recorderTwo = createPerfSink({ enabled: true });
      if (!recorderTwo) {
        throw new Error("expected perf recorder");
      }
      runWithPerf(recorderTwo, () => {
        runGitRaw(["rev-parse", "--is-inside-work-tree"], { cwd: repo });
        runGitRaw(["status", "--porcelain"], { cwd: repo });
      });
      const twoOpResolutions = recorderTwo
        .toJSON()
        .phases.filter((phase) => phase.name === "git-hooks-path").length;
      assert.equal(twoOpResolutions, 2, "two git operations must resolve the trusted hooks path exactly twice");
    } finally {
      nodeFs.rmSync(repo, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
    }
  });
});
