// AUDIT KEEP_REAL_GIT: trusted git resolves real hooks path once per op
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { runGitRaw } from "../../../src/platform/proc.js";
import { createPerfSink, runWithPerf } from "../../../src/platform/perf.js";
import { buildGitInterlockProvenanceRecord, writeInterlockMeta } from "../../../src/git/interlockMeta.js";
import { gitInterlockHooksDir, repoWorkspaceDir } from "../../../src/workspace/paths.js";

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
      runGitRaw(["init", "-q"], { cwd: repo });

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

  // In an integrated repo the resolver must read the local core.hooksPath from
  // the shared per-repo config snapshot, not spawn `git config` for every git
  // op. Establish interlock metadata so the resolver runs its full path, then
  // run many git ops and assert exactly one config subprocess is spawned for the
  // whole repo. Before the fix each op spawned its own `git config` read that
  // bypassed the snapshot, so a regression that reintroduces per-op resolution
  // drops this count back to zero cache loads and fails here.
  it("loads core.hooksPath from the shared snapshot once for an integrated repo", () => {
    const repo = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-hooks-shared-")));
    try {
      runGitRaw(["init", "-q"], { cwd: repo });

      const workspaceDir = repoWorkspaceDir(repo);
      const managedHooksDir = gitInterlockHooksDir(workspaceDir);
      runGitRaw(["config", "core.hooksPath", managedHooksDir], { cwd: repo });
      const record = buildGitInterlockProvenanceRecord({
        repoRoot: repo,
        priorHooksPath: ".git/hooks",
        scope: "repo",
        generation: 1,
        capturedAt: new Date().toISOString(),
        currentConfig: "",
      });
      writeInterlockMeta(workspaceDir, record, "");

      const recorder = createPerfSink({ enabled: true });
      if (!recorder) {
        throw new Error("expected perf recorder");
      }
      const opCount = 8;
      runWithPerf(recorder, () => {
        for (let i = 0; i < opCount; i += 1) {
          runGitRaw(["status", "--porcelain"], { cwd: repo });
        }
      });
      const phases = recorder.toJSON().phases;
      const resolutions = phases.filter((phase) => phase.name === "git-hooks-path").length;
      const configSubprocesses = phases.filter((phase) => phase.name === "git:config").length;
      assert.equal(resolutions, opCount, "each git operation must resolve the trusted hooks path once");
      assert.equal(configSubprocesses, 1, "many git operations must share one core.hooksPath snapshot load, not spawn git config per op");
    } finally {
      nodeFs.rmSync(repo, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 });
    }
  });
});
