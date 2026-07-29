import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { buildGitInterlockProvenanceRecord, readInterlockMeta, writeInterlockMeta } from "../../../src/git/interlockMeta.js";
import { repoWorkspaceDir } from "../../../src/workspace/paths.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

interface HookBoundaryFixture {
  repo: RealSdRepo;
  scratchRoot: string;
  markerPath: string;
  ownHooksDir: string;
}

type HookEnvelope = {
  status?: string;
  warning?: string;
  warnings?: Array<unknown>;
  data?: {
    hooks?: Array<Record<string, unknown>>;
  };
};

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

function writeHook(hooksDir: string, hookName: string, body: string): void {
  nodeFs.mkdirSync(hooksDir, { recursive: true });
  const hookPath = path.join(hooksDir, hookName);
  nodeFs.writeFileSync(hookPath, body, "utf8");
  nodeFs.chmodSync(hookPath, 0o755);
}

function countMarkerLines(markerPath: string): number {
  if (!nodeFs.existsSync(markerPath)) {
    return 0;
  }
  const contents = nodeFs.readFileSync(markerPath, "utf8");
  return contents.match(/[^\r\n]+/g)?.length ?? 0;
}

function readMarkerLine(markerPath: string): string {
  const contents = nodeFs.readFileSync(markerPath, "utf8");
  return contents.split(/\r?\n/).filter((line) => line.trim() !== "").at(-1) ?? "";
}

function parseEnvelope(stdout: string): HookEnvelope {
  return JSON.parse(stdout) as HookEnvelope;
}

function getHookEntry(envelope: HookEnvelope, hookName: string): Record<string, unknown> | undefined {
  const hooks = Array.isArray(envelope.data?.hooks) ? envelope.data!.hooks! : [];
  return hooks.find((entry) => entry.hook === hookName) as Record<string, unknown> | undefined;
}

function buildHookBody(markerPath: string): string {
  return `#!/usr/bin/env sh\nprintf '%s\\n' "$1|$2|$3" >> '${markerPath.replace(/'/g, "'\\''")}'\nprintf '%s\\n' "$1|$2|$3"\n`;
}

function buildHookErrorBody(markerPath: string): string {
  return `#!/usr/bin/env sh\nprintf '%s\\n' "$1|$2|$3" >> '${markerPath.replace(/'/g, "'\\''")}'\nprintf '%s\\n' "$1|$2|$3" >&2\nexit 3\n`;
}

/**
 * Advance the current stream by one commit through soda's own submit path.
 *
 * Raw `git commit` and raw `git checkout --detach` are both refused inside an
 * sd-adopted repo: the managed pre-commit hook blocks the former and the
 * reference-transaction hook aborts the latter with "update aborted by the
 * reference-transaction hook". A fixture that ignores those exit codes leaves
 * HEAD unmoved and makes every moving-switch arm fail as though the feature
 * were missing, so this asserts that HEAD really advanced.
 */
async function createStreamCommit(repo: RealSdRepo, rel: string, content: string, message: string): Promise<string> {
  const before = repo.git(["rev-parse", "HEAD"]).stdout.trim();
  repo.writeFile(rel, content);
  const submit = await repo.runSd(["submit", "-d", message]);
  assert.equal(submit.status, 0, `setup: sd submit must succeed on the stream: ${combineOutput(submit)}`);
  const after = repo.git(["rev-parse", "HEAD"]).stdout.trim();
  assert.notEqual(after, before, "setup: the stream commit must move HEAD, otherwise the later switch cannot move it back");
  return after;
}

async function createHookBoundaryFixture(options: { hookBody?: string | ((markerPath: string) => string) } = {}): Promise<HookBoundaryFixture> {
  const scratchRoot = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-hook-checkout-boundary-")));
  const repo = new RealSdRepo();

  try {
    repo.commit("README.md", "base\n", "seed");
    repo.git(["branch", "-M", "main"]);

    const init = await repo.runSd(["init"]);
    assert.equal(init.status, 0, `setup: sd init must succeed: ${combineOutput(init)}`);

    const workspaceDir = repoWorkspaceDir(repo.cwd);
    const interlockRecord = buildGitInterlockProvenanceRecord({
      repoRoot: repo.cwd,
      priorHooksPath: ".git/hooks",
      scope: "repo",
      generation: 1,
      capturedAt: new Date().toISOString(),
      currentConfig: "",
    });
    writeInterlockMeta(workspaceDir, interlockRecord, "");

    const interlockMeta = readInterlockMeta(workspaceDir);
    assert.ok(interlockMeta, "setup: interlock metadata must be available before hook capture");
    const ownHooksDir = interlockMeta.resolvedHooksPath;
    const markerPath = path.join(scratchRoot, "hook-marker.log");
    const hookBody = typeof options.hookBody === "function"
      ? options.hookBody(markerPath)
      : (options.hookBody ?? buildHookBody(markerPath));
    writeHook(ownHooksDir, "post-checkout", hookBody);

    return { repo, scratchRoot, markerPath, ownHooksDir };
  } catch (error) {
    repo.destroy();
    nodeFs.rmSync(scratchRoot, { recursive: true, force: true });
    throw error;
  }
}

describe("lifecycle hook checkout boundary", () => {
  it("runs the repo's own post-checkout hook exactly once after a moving stream switch", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      const initialHead = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      assert.ok(initialHead, "setup: the fixture repo must have a current HEAD before creating the stream");

      const createStream = await fixture.repo.runSd(["stream", "alpha"]);
      assert.equal(createStream.status, 0, `setup: creating a new stream must succeed: ${combineOutput(createStream)}`);

      const streamHeadAfterCreate = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(streamHeadAfterCreate, initialHead, "setup: creating a new stream should fork from the current commit");

      await createStreamCommit(fixture.repo, "stream.txt", "stream\n", "stream commit");
      const streamHeadAfterCommit = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      assert.ok(streamHeadAfterCommit, "setup: the stream commit must be created before switching back to default");

      nodeFs.rmSync(fixture.markerPath, { force: true });
      const previousHead = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      const movingSwitch = await fixture.repo.runSd(["stream", "default"]);

      const envelope = parseEnvelope(movingSwitch.stdout);
      const postCheckout = getHookEntry(envelope, "post-checkout");
      assert.ok(postCheckout, "AssertionError: expected the sd stream envelope data to carry a post-checkout lifecycle hook entry with ran true and exitCode 0, but no hooks entry was present");
      assert.equal(postCheckout!.ran, true, "AssertionError: expected the post-checkout lifecycle hook entry to carry ran true");
      assert.equal(postCheckout!.exitCode, 0, "AssertionError: expected the post-checkout lifecycle hook entry to carry exitCode 0");
      assert.equal(typeof postCheckout!.durationMs, "number", "AssertionError: expected the post-checkout lifecycle hook entry to carry a numeric durationMs");
      assert.equal(countMarkerLines(fixture.markerPath), 1, "AssertionError: expected the post-checkout hook marker file to contain exactly one line");

      const newHead = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      const markerLine = readMarkerLine(fixture.markerPath).trim();
      assert.equal(markerLine, `${previousHead}|${newHead}|1`, "AssertionError: expected the post-checkout hook marker line to record the git argument contract [previousHead, newHead, \"1\"]");
      assert.ok(
        typeof postCheckout!.outputPreview === "string" && (postCheckout!.outputPreview as string).includes(`${previousHead}|${newHead}|1`),
        "AssertionError: expected the post-checkout lifecycle hook entry outputPreview to include the hook's printed marker",
      );
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("records the git argument contract for the post-checkout hook", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      const initialHead = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      assert.ok(initialHead, "setup: the fixture repo must have a current HEAD before creating the stream");

      const createStream = await fixture.repo.runSd(["stream", "alpha"]);
      assert.equal(createStream.status, 0, `setup: creating a new stream must succeed: ${combineOutput(createStream)}`);

      await createStreamCommit(fixture.repo, "stream.txt", "stream\n", "stream commit");
      nodeFs.rmSync(fixture.markerPath, { force: true });
      const previousHead = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      const movingSwitch = await fixture.repo.runSd(["stream", "default"]);
      const envelope = parseEnvelope(movingSwitch.stdout);
      const postCheckout = getHookEntry(envelope, "post-checkout");
      assert.ok(postCheckout, "AssertionError: expected the sd stream envelope data to carry a post-checkout lifecycle hook entry with ran true and exitCode 0, but no hooks entry was present");
      const newHead = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      const markerLine = readMarkerLine(fixture.markerPath).trim();
      const recordedArgs = markerLine.split("|");
      assert.equal(recordedArgs.length, 3, "AssertionError: expected the post-checkout hook marker line to record exactly three arguments");
      assert.deepStrictEqual(recordedArgs, [previousHead, newHead, "1"], "AssertionError: expected the post-checkout hook marker line to record [previousHead, newHead, \"1\"]");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("does not run the post-checkout hook for a non-moving stream switch", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      const beforeSwitchCount = countMarkerLines(fixture.markerPath);
      const stream = await fixture.repo.runSd(["stream", "alpha"]);
      const envelope = parseEnvelope(stream.stdout);
      const hooks = Array.isArray(envelope.data?.hooks) ? envelope.data!.hooks! : [];
      assert.deepStrictEqual(hooks, [], "AssertionError: expected the sd stream envelope to contain no lifecycle hooks for a non-moving stream switch");
      assert.equal(countMarkerLines(fixture.markerPath), beforeSwitchCount, "AssertionError: expected the post-checkout marker line count to stay unchanged after a non-moving stream switch");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("skips the post-checkout hook when --no-hooks is specified", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      const createStream = await fixture.repo.runSd(["stream", "alpha"]);
      assert.equal(createStream.status, 0, `setup: creating a new stream must succeed: ${combineOutput(createStream)}`);
      await createStreamCommit(fixture.repo, "stream.txt", "stream\n", "stream commit");
      nodeFs.rmSync(fixture.markerPath, { force: true });
      const beforeSwitchCount = countMarkerLines(fixture.markerPath);
      const stream = await fixture.repo.runSd(["stream", "default", "--no-hooks"]);
      const envelope = parseEnvelope(stream.stdout);
      const postCheckout = getHookEntry(envelope, "post-checkout");
      assert.ok(postCheckout, "AssertionError: expected the sd stream envelope data to carry a post-checkout lifecycle hook entry with skipped flag, but no hooks entry was present");
      assert.equal(postCheckout!.ran, false, "AssertionError: expected the post-checkout lifecycle hook entry to have ran false with --no-hooks");
      assert.equal(postCheckout!.skipped, "flag", "AssertionError: expected the post-checkout lifecycle hook entry to be skipped with the --no-hooks flag");
      assert.equal(countMarkerLines(fixture.markerPath), beforeSwitchCount, "AssertionError: expected the post-checkout marker line count to remain unchanged with --no-hooks");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("treats a post-checkout hook that exits nonzero as a warning instead of an error", async () => {
    const fixture = await createHookBoundaryFixture({
      hookBody: (markerPath) => buildHookErrorBody(markerPath),
    });
    try {
      const createStream = await fixture.repo.runSd(["stream", "alpha"]);
      assert.equal(createStream.status, 0, `setup: creating a new stream must succeed: ${combineOutput(createStream)}`);
      await createStreamCommit(fixture.repo, "stream.txt", "stream\n", "stream commit");
      nodeFs.rmSync(fixture.markerPath, { force: true });
      const stream = await fixture.repo.runSd(["stream", "default"]);

      assert.equal(stream.status, 0, `setup: sd stream default must succeed even when the post-checkout hook exits nonzero: ${combineOutput(stream)}`);
      const envelope = parseEnvelope(stream.stdout);
      assert.equal(envelope.status, "ok", "AssertionError: expected the sd stream envelope status to remain ok when the post-checkout hook exits nonzero");
      const postCheckout = getHookEntry(envelope, "post-checkout");
      assert.ok(postCheckout, "AssertionError: expected the sd stream envelope data to carry a post-checkout lifecycle hook entry with exitCode 3, but no hooks entry was present");
      assert.equal(postCheckout!.ran, true, "AssertionError: expected the post-checkout lifecycle hook entry to carry ran true when the hook exits nonzero");
      assert.equal(postCheckout!.exitCode, 3, "AssertionError: expected the post-checkout lifecycle hook entry to carry exitCode 3 when the hook exits nonzero");
      const branchHead = fixture.repo.git(["symbolic-ref", "--short", "HEAD"]).stdout.trim();
      assert.equal(branchHead, "main", "AssertionError: expected HEAD to remain attached to the default branch after a nonzero-exit post-checkout hook");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("skips the post-checkout hook when lifecycleHooks.enabled is false", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      const disable = await fixture.repo.runSd(["config", "set", "--workspace", "lifecycleHooks.enabled", "false"]);
      assert.equal(disable.status, 0, `setup: disabling lifecycleHooks.enabled must succeed: ${combineOutput(disable)}`);

      const createStream = await fixture.repo.runSd(["stream", "alpha"]);
      assert.equal(createStream.status, 0, `setup: creating a new stream must succeed: ${combineOutput(createStream)}`);
      await createStreamCommit(fixture.repo, "stream.txt", "stream\n", "stream commit");
      nodeFs.rmSync(fixture.markerPath, { force: true });
      const beforeSwitchCount = countMarkerLines(fixture.markerPath);

      const stream = await fixture.repo.runSd(["stream", "default"]);
      assert.equal(stream.status, 0, `setup: sd stream default must succeed: ${combineOutput(stream)}`);

      const postCheckout = getHookEntry(parseEnvelope(stream.stdout), "post-checkout");
      assert.ok(postCheckout, "AssertionError: expected a post-checkout entry reporting that config disabled the hook");
      assert.equal(postCheckout!.ran, false, "AssertionError: expected ran false when lifecycleHooks.enabled is false");
      assert.equal(postCheckout!.skipped, "config", "AssertionError: expected the skipped reason to be config for the post-checkout boundary");
      assert.equal(countMarkerLines(fixture.markerPath), beforeSwitchCount, "AssertionError: expected the post-checkout hook never to have run when disabled by config");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });
});
