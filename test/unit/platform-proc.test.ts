import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { runCli } from "../../src/cli/runCli.js";
import { makeCaptureHost } from "../../src/platform/host.js";
import {
  hiddenBrowserWindowSpawnOptions,
  hiddenSpawnSyncOptions,
  realGitRun,
  realGitRunAsync,
  runGitRawAsync,
  runSetup,
  setGitSpawnWarn,
  type GitBackend,
} from "../../src/platform/proc.js";
import { mergeFfOnly, resetHardAsync } from "../../src/git/ops.js";
import { installRunnerGitBackend, installStubGitBackend, testGitBackend } from "../support/testBackend.js";

describe("platform process seam", () => {
  it("hides synchronous subprocess launches on Windows", () => {
    const options = hiddenSpawnSyncOptions({ cwd: "repo" });

    assert.equal(options.windowsHide, true);
    assert.equal(options.cwd, "repo");
  });

  it("hides vdiff browser-window launcher processes on Windows", () => {
    const options = hiddenBrowserWindowSpawnOptions();

    assert.equal(options.windowsHide, true);
    assert.equal(options.stdio, "ignore");
  });

  it("routes async git calls through the runner-installed async backend", async () => {
    installRunnerGitBackend("memory");
    testGitBackend.drainCalls();
    const repoRoot = mkdtempSync(join(tmpdir(), "soda-async-git-"));

    try {
      const result = await runGitRawAsync(["init"], { cwd: repoRoot });

      assert.equal(result.status, 0);
      assert.deepEqual(testGitBackend.drainCalls(), [["init"]]);
    } finally {
      rmSync(repoRoot, { recursive: true, force: true });
    }
  });

  it("keeps the event loop responsive while a fast-forward checkout runs", async () => {
    const repoRoot = mkdtempSync(join(tmpdir(), "soda-async-fast-forward-"));
    let timerFired = false;
    let asyncCalled = false;
    const result = { status: 0, stdout: Buffer.alloc(0), stderr: "" };
    const backend: GitBackend = {
      run: () => result,
      runAsync: async () => {
        asyncCalled = true;
        await new Promise<void>((resolve) => setImmediate(resolve));
        return result;
      },
      readHead: () => ({ sha: null, ref: null }),
    };
    installStubGitBackend(backend);

    try {
      setImmediate(() => {
        timerFired = true;
      });

      const merged = await mergeFfOnly("incoming", repoRoot);

      assert.equal(merged.status, 0);
      assert.equal(asyncCalled, true, "fast-forward must use the asynchronous git backend");
      assert.equal(timerFired, true, "fast-forward must yield so lock heartbeats can run");
    } finally {
      installRunnerGitBackend("memory");
      rmSync(repoRoot, { recursive: true, force: true });
    }
  });

  it("keeps the event loop responsive while a forced checkout runs", async () => {
    const repoRoot = mkdtempSync(join(tmpdir(), "soda-async-reset-hard-"));
    let timerFired = false;
    let asyncCalled = false;
    const result = { status: 0, stdout: Buffer.alloc(0), stderr: "" };
    const backend: GitBackend = {
      run: () => result,
      runAsync: async () => {
        asyncCalled = true;
        await new Promise<void>((resolve) => setImmediate(resolve));
        return result;
      },
      readHead: () => ({ sha: null, ref: null }),
    };
    installStubGitBackend(backend);

    try {
      setImmediate(() => {
        timerFired = true;
      });

      const reset = await resetHardAsync("incoming", repoRoot);

      assert.equal(reset.status, 0);
      assert.equal(asyncCalled, true, "forced checkout must use the asynchronous git backend");
      assert.equal(timerFired, true, "forced checkout must yield so lock heartbeats can run");
    } finally {
      installRunnerGitBackend("memory");
      rmSync(repoRoot, { recursive: true, force: true });
    }
  });

  it("routes package-manager setup through the runner-installed backend", () => {
    installRunnerGitBackend("memory");

    const result = runSetup("npm", ["ci"], "/x");

    assert.deepEqual(result, { status: 0, stdout: "", stderr: "" });
  });

  it("writes git-spawn notices through the host stderr writer and still returns the git result", () => {
    const homeDir = mkdtempSync(join(tmpdir(), "sd-git-spawn-host-"));
    const cap = makeCaptureHost({ homeDir });
    setGitSpawnWarn((line) => cap.host.err(line));
    try {
      const result = realGitRun(["--version"], { cwd: tmpdir() });

      assert.equal(result.status, 0);
      assert.match(result.stdout.toString("utf8"), /^git version /);
      assert.equal(cap.stderr(), "soda: git spawn: git --version\n");
    } finally {
      setGitSpawnWarn(null);
      rmSync(homeDir, { recursive: true, force: true });
    }
  });

  it("writes a git-spawn notice to stderr before a real git subprocess and still returns the result", () => {
    const notices: string[] = [];
    setGitSpawnWarn((line) => {
      notices.push(line);
    });
    try {
      const result = realGitRun(["--version"], { cwd: tmpdir() });

      assert.equal(result.status, 0);
      assert.match(result.stdout.toString("utf8"), /^git version /);
      assert.deepEqual(notices, ["soda: git spawn: git --version\n"]);
    } finally {
      setGitSpawnWarn(null);
    }
  });

  it("clears git-spawn notices at the end of runCli so a later real git call still returns", async () => {
    setGitSpawnWarn(() => {
      throw new Error("git-spawn warn leaked across runCli");
    });
    const homeDir = mkdtempSync(join(tmpdir(), "sd-git-spawn-"));
    try {
      const cap = makeCaptureHost({ homeDir });
      await runCli(["help"], cap.host);
      const result = realGitRun(["--version"], { cwd: tmpdir() });

      assert.equal(result.status, 0);
      assert.match(result.stdout.toString("utf8"), /^git version /);
    } finally {
      setGitSpawnWarn(null);
      rmSync(homeDir, { recursive: true, force: true });
    }
  });

  it("writes a git-spawn notice before an async real git subprocess and still returns the result", async () => {
    const notices: string[] = [];
    setGitSpawnWarn((line) => {
      notices.push(line);
    });
    try {
      const result = await realGitRunAsync(["--version"], { cwd: tmpdir() });

      assert.equal(result.status, 0);
      assert.match(result.stdout.toString("utf8"), /^git version /);
      assert.deepEqual(notices, ["soda: git spawn: git --version\n"]);
    } finally {
      setGitSpawnWarn(null);
    }
  });

});
