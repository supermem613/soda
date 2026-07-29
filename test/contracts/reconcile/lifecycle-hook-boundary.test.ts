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
  remoteDir: string;
  upstreamDir: string;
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

function parseEnvelope(stdout: string): HookEnvelope {
  return JSON.parse(stdout) as HookEnvelope;
}

function getHookEntry(envelope: HookEnvelope, hookName: string): Record<string, unknown> | undefined {
  const hooks = Array.isArray(envelope.data?.hooks) ? envelope.data!.hooks! : [];
  return hooks.find((entry) => entry.hook === hookName) as Record<string, unknown> | undefined;
}

function hasWarning(envelope: HookEnvelope): boolean {
  if (typeof envelope.warning === "string" && envelope.warning.trim() !== "") {
    return true;
  }
  if (Array.isArray(envelope.warnings)) {
    return envelope.warnings.some((entry) => {
      if (typeof entry === "string") {
        return entry.trim() !== "";
      }
      if (typeof entry === "object" && entry !== null && "message" in entry) {
        const message = (entry as { message?: unknown }).message;
        return typeof message === "string" && message.trim() !== "";
      }
      return false;
    });
  }
  return false;
}

function buildHookBody(markerPath: string): string {
  return `#!/usr/bin/env sh\nprintf '%s\\n' 'hook line' >> '${markerPath.replace(/'/g, "'\\''")}'\necho 'hook stdout marker'\n`;
}

function buildHookErrorBody(markerPath: string): string {
  return `#!/usr/bin/env sh\nprintf '%s\\n' 'hook line' >> '${markerPath.replace(/'/g, "'\\''")}'\necho 'hook stderr marker' >&2\nexit 3\n`;
}

async function createHookBoundaryFixture(options: { hookBody?: string | ((markerPath: string) => string) } = {}): Promise<HookBoundaryFixture> {
  const scratchRoot = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-hook-boundary-")));
  const remoteDir = path.join(scratchRoot, "remote.git");
  const upstreamDir = path.join(scratchRoot, "upstream");
  const repo = new RealSdRepo();

  try {
    repo.commit("README.md", "base\n", "seed");
    repo.git(["branch", "-M", "main"]);

    const remoteInit = repo.gitIn(scratchRoot, ["init", "--bare", "-b", "main", remoteDir]);
    assert.equal(remoteInit.status, 0, `setup: bare remote init must succeed: ${remoteInit.stderr || remoteInit.stdout}`);

    repo.git(["remote", "add", "origin", remoteDir]);
    const seedPush = await repo.runSd(["push"]);
    assert.equal(seedPush.status, 0, `setup: seed push to origin/main must succeed: ${seedPush.stderr || seedPush.stdout}`);

    const upstreamClone = repo.gitIn(scratchRoot, ["clone", "-q", remoteDir, upstreamDir]);
    assert.equal(upstreamClone.status, 0, `setup: clone must seed an upstream repo: ${upstreamClone.stderr || upstreamClone.stdout}`);
    const upstreamConfigName = repo.gitIn(upstreamDir, ["config", "user.name", "upstream"]);
    assert.equal(upstreamConfigName.status, 0, `setup: configure upstream git user.name: ${upstreamConfigName.stderr || upstreamConfigName.stdout}`);
    const upstreamConfigEmail = repo.gitIn(upstreamDir, ["config", "user.email", "upstream@soda.test"]);
    assert.equal(upstreamConfigEmail.status, 0, `setup: configure upstream git user.email: ${upstreamConfigEmail.stderr || upstreamConfigEmail.stdout}`);
    nodeFs.writeFileSync(path.join(upstreamDir, "README.md"), "base\nupstream\n", "utf8");
    const upstreamAdd = repo.gitIn(upstreamDir, ["add", "README.md"]);
    assert.equal(upstreamAdd.status, 0, `setup: stage the upstream advance: ${upstreamAdd.stderr || upstreamAdd.stdout}`);
    const upstreamCommit = repo.gitIn(upstreamDir, ["commit", "-qm", "advance origin"]);
    assert.equal(upstreamCommit.status, 0, `setup: commit the upstream advance: ${upstreamCommit.stderr || upstreamCommit.stdout}`);
    const upstreamPush = repo.gitIn(upstreamDir, ["push", "-q", "origin", "main"]);
    assert.equal(upstreamPush.status, 0, `setup: push the upstream advance to origin/main: ${upstreamPush.stderr || upstreamPush.stdout}`);

    const localHead = repo.git(["rev-parse", "HEAD"]).stdout.trim();
    const remoteHead = repo.gitIn(remoteDir, ["rev-parse", "HEAD"]).stdout.trim();
    assert.notEqual(localHead, remoteHead, "setup: the pull must start from a repo that is behind the remote before the fast-forward");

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
    writeHook(ownHooksDir, "post-merge", hookBody);

    return { repo, scratchRoot, remoteDir, upstreamDir, markerPath, ownHooksDir };
  } catch (error) {
    repo.destroy();
    nodeFs.rmSync(scratchRoot, { recursive: true, force: true });
    throw error;
  }
}

function advanceUpstreamAgain(fixture: HookBoundaryFixture): void {
  nodeFs.writeFileSync(path.join(fixture.upstreamDir, "README.md"), "base\nupstream\nanother\n", "utf8");
  const upstreamAdd = fixture.repo.gitIn(fixture.upstreamDir, ["add", "README.md"]);
  assert.equal(upstreamAdd.status, 0, `setup: stage the next upstream advance: ${upstreamAdd.stderr || upstreamAdd.stdout}`);
  const upstreamCommit = fixture.repo.gitIn(fixture.upstreamDir, ["commit", "-qm", "advance again"]);
  assert.equal(upstreamCommit.status, 0, `setup: commit the next upstream advance: ${upstreamCommit.stderr || upstreamCommit.stdout}`);
  const upstreamPush = fixture.repo.gitIn(fixture.upstreamDir, ["push", "-q", "origin", "main"]);
  assert.equal(upstreamPush.status, 0, `setup: push the next upstream advance to origin/main: ${upstreamPush.stderr || upstreamPush.stdout}`);
}

describe("lifecycle hook boundary", () => {
  it("runs the repo's own post-merge hook exactly once after a fast-forward pull", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      advanceUpstreamAgain(fixture);
      const localHead = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      const remoteHead = fixture.repo.gitIn(fixture.remoteDir, ["rev-parse", "HEAD"]).stdout.trim();
      assert.notEqual(localHead, remoteHead, "setup: the pull must start from a repo that is behind the remote before the fast-forward");

      const pull = await fixture.repo.runSd(["pull"]);

      const envelope = parseEnvelope(pull.stdout);
      const postMerge = getHookEntry(envelope, "post-merge");
      assert.ok(postMerge, "AssertionError: expected the sd pull envelope data to carry a post-merge lifecycle hook entry with ran true and exitCode 0, but no hooks entry was present");
      assert.equal(postMerge!.ran, true, "AssertionError: expected the post-merge lifecycle hook entry to carry ran true");
      assert.equal(postMerge!.exitCode, 0, "AssertionError: expected the post-merge lifecycle hook entry to carry exitCode 0");
      assert.equal(typeof postMerge!.durationMs, "number", "AssertionError: expected the post-merge lifecycle hook entry to carry a numeric durationMs");
      assert.ok(typeof postMerge!.outputPreview === "string" && (postMerge!.outputPreview as string).includes("hook stdout marker"), "AssertionError: expected the post-merge lifecycle hook entry outputPreview to include the hook's printed marker");
      assert.equal(countMarkerLines(fixture.markerPath), 1, "AssertionError: expected the post-merge hook marker file to contain exactly one line");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("does not run the post-merge hook again when the repo is already up to date", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      const initialPull = await fixture.repo.runSd(["pull"]);
      assert.equal(initialPull.status, 0, `setup: the initial fast-forward pull must succeed: ${initialPull.stderr || initialPull.stdout}`);
      const beforeSecondPullCount = countMarkerLines(fixture.markerPath);

      const secondPull = await fixture.repo.runSd(["pull"]);

      const envelope = parseEnvelope(secondPull.stdout);
      const hooks = Array.isArray(envelope.data?.hooks) ? envelope.data!.hooks! : [];
      assert.deepStrictEqual(hooks, [], "AssertionError: expected the sd pull envelope to contain no lifecycle hooks for an up-to-date pull");
      assert.equal(countMarkerLines(fixture.markerPath), beforeSecondPullCount, "AssertionError: expected the post-merge marker line count to stay unchanged after an up-to-date pull");
      assert.equal(countMarkerLines(fixture.markerPath), 1, "AssertionError: expected the post-merge hook marker file to contain exactly one line after the initial fast-forward");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("skips the post-merge hook when --no-hooks is specified", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      const beforePullCount = countMarkerLines(fixture.markerPath);
      const pull = await fixture.repo.runSd(["pull", "--no-hooks"]);

      const envelope = parseEnvelope(pull.stdout);
      const postMerge = getHookEntry(envelope, "post-merge");
      assert.ok(postMerge, "AssertionError: expected the sd pull envelope data to carry a post-merge lifecycle hook entry with skipped flag, but no hooks entry was present");
      assert.equal(postMerge!.ran, false, "AssertionError: expected the post-merge lifecycle hook entry to have ran false with --no-hooks");
      assert.equal(postMerge!.skipped, "flag", "AssertionError: expected the post-merge lifecycle hook entry to be skipped with the --no-hooks flag");
      assert.equal(countMarkerLines(fixture.markerPath), beforePullCount, "AssertionError: expected the post-merge marker line count to remain unchanged with --no-hooks");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("skips the post-merge hook when preview mode is requested", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      const beforePullCount = countMarkerLines(fixture.markerPath);
      const pull = await fixture.repo.runSd(["pull", "-n"]);

      const envelope = parseEnvelope(pull.stdout);
      const postMerge = getHookEntry(envelope, "post-merge");
      assert.ok(postMerge, "AssertionError: expected the sd pull envelope data to carry a post-merge lifecycle hook entry with skipped preview, but no hooks entry was present");
      assert.equal(postMerge!.ran, false, "AssertionError: expected the post-merge lifecycle hook entry to have ran false in preview mode");
      assert.equal(postMerge!.skipped, "preview", "AssertionError: expected the post-merge lifecycle hook entry to be skipped with preview mode");
      assert.equal(countMarkerLines(fixture.markerPath), beforePullCount, "AssertionError: expected the post-merge marker line count to remain unchanged in preview mode");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("treats a post-merge hook that exits nonzero as a warning instead of an error", async () => {
    const fixture = await createHookBoundaryFixture({
      hookBody: (markerPath) => buildHookErrorBody(markerPath),
    });
    try {
      const pull = await fixture.repo.runSd(["pull"]);
      assert.equal(pull.status, 0, `setup: sd pull must succeed even when the post-merge hook exits nonzero: ${combineOutput(pull)}`);

      const envelope = parseEnvelope(pull.stdout);
      assert.equal(envelope.status, "ok", "AssertionError: expected the sd pull envelope status to remain ok when the post-merge hook exits nonzero");
      const postMerge = getHookEntry(envelope, "post-merge");
      assert.ok(postMerge, "AssertionError: expected the sd pull envelope data to carry a post-merge lifecycle hook entry with exitCode 3, but no hooks entry was present");
      assert.equal(postMerge!.ran, true, "AssertionError: expected the post-merge lifecycle hook entry to carry ran true when the hook exits nonzero");
      assert.equal(postMerge!.exitCode, 3, "AssertionError: expected the post-merge lifecycle hook entry to carry exitCode 3 when the hook exits nonzero");
      assert.ok(hasWarning(envelope), "AssertionError: expected the sd pull envelope to include a warning when the post-merge hook exits nonzero");
      const head = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      const remoteHead = fixture.repo.gitIn(fixture.remoteDir, ["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(head, remoteHead, "AssertionError: expected HEAD to equal the new fast-forwarded tip after a nonzero-exit hook");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("emits the lifecycle hook envelope as JSON-only stdout for a fast-forward pull", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      const pull = await fixture.repo.runSd(["pull"]);
      assert.doesNotThrow(() => JSON.parse(pull.stdout), "AssertionError: expected the full sd pull stdout to be valid JSON");
      const envelope = parseEnvelope(pull.stdout);
      const postMerge = getHookEntry(envelope, "post-merge");
      assert.ok(postMerge, "AssertionError: expected the sd pull envelope data to carry a post-merge lifecycle hook entry in JSON-only mode, but no hooks entry was present");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });
});
