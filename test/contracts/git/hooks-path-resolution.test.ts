import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { writeLocalConfigValue } from "../../../src/git/configCache.js";
import { buildGitInterlockProvenanceRecord, writeInterlockMeta } from "../../../src/git/interlockMeta.js";
import { createPerfSink, runWithPerf } from "../../../src/platform/perf.js";
import { runGitRaw } from "../../../src/platform/proc.js";
import { removeTempDir } from "../../support/temp.js";
import { gitInterlockHooksDir, gitInterlockTrustedHooksDir, repoWorkspaceDir } from "../../../src/workspace/paths.js";
import { materializePlainSeed } from "./plain-seed.js";

// A trusted git operation must resolve the trusted hooks path exactly once.
// The "git-hooks-path" span is recorded once per resolution, so counting spans
// pins the one-resolution-per-operation ratio. Runs under the production PAL so
// runGitRaw drives the real subprocess backend.
describe("trusted git resolves the hooks path once per operation", () => {
  it("resolves the trusted hooks path exactly once for a single git operation", () => {
    const repo = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-hooks-once-")));
    try {
      materializePlainSeed(repo);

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
      removeTempDir(repo);
    }
  });

  // Integrated repos no longer spawn `git config` to learn core.hooksPath for
  // trusted calls. The trusted path is the workspace git-hooks-trusted dir when
  // interlock metadata is present. Pin zero config subprocesses across many ops
  // and assert the trusted dir is materialized.
  it("uses the trusted hooks dir without spawning git config for an integrated repo", () => {
    const repo = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-hooks-shared-")));
    try {
      materializePlainSeed(repo);

      const workspaceDir = repoWorkspaceDir(repo);
      const managedHooksDir = gitInterlockHooksDir(workspaceDir);
      // FS write — pin still asserts zero git:config on the trusted path below.
      assert.equal(
        writeLocalConfigValue(repo, "core.hooksPath", managedHooksDir),
        true,
        "fixture must FS-write core.hooksPath without a git config spawn",
      );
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
      const opCount = 3;
      runWithPerf(recorder, () => {
        for (let i = 0; i < opCount; i += 1) {
          runGitRaw(["status", "--porcelain"], { cwd: repo });
        }
      });
      const phases = recorder.toJSON().phases;
      const resolutions = phases.filter((phase) => phase.name === "git-hooks-path").length;
      const configSubprocesses = phases.filter((phase) => phase.name === "git:config").length;
      assert.equal(resolutions, opCount, "each git operation must resolve the trusted hooks path once");
      assert.equal(
        configSubprocesses,
        0,
        "trusted git must not spawn git config to resolve hooks path once interlock metadata exists",
      );
      assert.ok(
        nodeFs.existsSync(gitInterlockTrustedHooksDir(workspaceDir)),
        "capturePriorHooks must materialize the trusted hooks directory",
      );
    } finally {
      removeTempDir(repo);
    }
  });
});
