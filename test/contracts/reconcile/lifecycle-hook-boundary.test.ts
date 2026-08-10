// AUDIT KEEP_REAL_GIT: real sh.exe post-merge process arms on pull/merge
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { buildGitInterlockProvenanceRecord, readInterlockMeta, writeInterlockMeta } from "../../../src/git/interlockMeta.js";
import { readRecords } from "../../../src/journal/log.js";
import { journalDir } from "../../../src/journal/paths.js";
import type { JournalEndRecord } from "../../../src/journal/types.js";
import { initializeOrAdopt } from "../../../src/workspace/initialize.js";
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
  return `#!/usr/bin/env sh\nprintf '%s\\n' "$#|$1" >> '${markerPath.replace(/'/g, "'\\''")}'\necho 'hook stdout marker'\n`;
}

function buildHookErrorBody(markerPath: string): string {
  return `#!/usr/bin/env sh\nprintf '%s\\n' "$#|$1" >> '${markerPath.replace(/'/g, "'\\''")}'\necho 'hook stderr marker' >&2\nexit 3\n`;
}

function advanceUpstream(repo: RealSdRepo, upstreamDir: string, contents: string, message: string): void {
  nodeFs.writeFileSync(path.join(upstreamDir, "README.md"), contents, "utf8");
  const add = repo.gitIn(upstreamDir, ["add", "README.md"]);
  assert.equal(add.status, 0, `setup: stage the upstream advance: ${add.stderr || add.stdout}`);
  const commit = repo.gitIn(upstreamDir, ["commit", "-qm", message]);
  assert.equal(commit.status, 0, `setup: commit the upstream advance: ${commit.stderr || commit.stdout}`);
  const push = repo.gitIn(upstreamDir, ["push", "-q", "origin", "main"]);
  assert.equal(push.status, 0, `setup: push the upstream advance to origin/main: ${push.stderr || push.stdout}`);
}

async function createHookBoundaryFixture(): Promise<HookBoundaryFixture> {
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
    // Setup-only seed: push with real git. The debt ledger counts runSd, not
    // fixture git, and the two boundary pulls below are the only product arms.
    const seedPush = repo.git(["push", "-u", "origin", "HEAD:main"]);
    assert.equal(seedPush.status, 0, `setup: seed push to origin/main must succeed: ${seedPush.stderr || seedPush.stdout}`);

    const upstreamClone = repo.gitIn(scratchRoot, ["clone", "-q", remoteDir, upstreamDir]);
    assert.equal(upstreamClone.status, 0, `setup: clone must seed an upstream repo: ${upstreamClone.stderr || upstreamClone.stdout}`);
    const upstreamConfigName = repo.gitIn(upstreamDir, ["config", "user.name", "upstream"]);
    assert.equal(upstreamConfigName.status, 0, `setup: configure upstream git user.name: ${upstreamConfigName.stderr || upstreamConfigName.stdout}`);
    const upstreamConfigEmail = repo.gitIn(upstreamDir, ["config", "user.email", "upstream@soda.test"]);
    assert.equal(upstreamConfigEmail.status, 0, `setup: configure upstream git user.email: ${upstreamConfigEmail.stderr || upstreamConfigEmail.stdout}`);
    advanceUpstream(repo, upstreamDir, "base\nupstream\n", "advance origin");

    // Adopt without runSd so setup does not spend the residual runSd budget.
    // RealSdRepo.runSd still auto-adopts on first call; this only makes the
    // workspace available early enough to plant interlock metadata and hooks.
    await initializeOrAdopt(repo.cwd);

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
    writeHook(ownHooksDir, "post-merge", buildHookBody(markerPath));

    return { repo, scratchRoot, remoteDir, upstreamDir, markerPath, ownHooksDir };
  } catch (error) {
    repo.destroy();
    nodeFs.rmSync(scratchRoot, { recursive: true, force: true });
    throw error;
  }
}

describe("lifecycle hook boundary", () => {
  // The real-git boundary is one fast-forward pull followed by a second
  // fast-forward pull after the hook body is swapped for one that exits
  // nonzero. Each fixture is a real repository, bare remote and clone, so
  // rebuilding one to change a hook body paid for a whole scenario none of the
  // assertions observe. The nonzero-exit arm runs last because it needs a fresh
  // upstream advance of its own.
  it("runs the repo's own post-merge hook exactly once, reports it in JSON, and treats a nonzero exit as a warning", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      const localHead = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      const remoteHead = fixture.repo.gitIn(fixture.remoteDir, ["rev-parse", "HEAD"]).stdout.trim();
      assert.notEqual(localHead, remoteHead, "setup: the pull must start from a repo that is behind the remote before the fast-forward");

      const pull = await fixture.repo.runSd(["pull"]);

      assert.doesNotThrow(() => JSON.parse(pull.stdout), "AssertionError: expected the full sd pull stdout to be valid JSON");
      const envelope = parseEnvelope(pull.stdout);
      const postMerge = getHookEntry(envelope, "post-merge");
      assert.ok(postMerge, "AssertionError: expected the sd pull envelope data to carry a post-merge lifecycle hook entry with ran true and exitCode 0, but no hooks entry was present");
      assert.equal(postMerge!.ran, true, "AssertionError: expected the post-merge lifecycle hook entry to carry ran true");
      assert.equal(postMerge!.exitCode, 0, "AssertionError: expected the post-merge lifecycle hook entry to carry exitCode 0");
      assert.equal(typeof postMerge!.durationMs, "number", "AssertionError: expected the post-merge lifecycle hook entry to carry a numeric durationMs");
      assert.ok(typeof postMerge!.outputPreview === "string" && (postMerge!.outputPreview as string).includes("hook stdout marker"), "AssertionError: expected the post-merge lifecycle hook entry outputPreview to include the hook's printed marker");
      assert.equal(countMarkerLines(fixture.markerPath), 1, "AssertionError: expected the post-merge hook marker file to contain exactly one line");
      const markerLine = readMarkerLine(fixture.markerPath);
      const expectedMarkerLine = "1|0";
      assert.equal(markerLine, expectedMarkerLine, `AssertionError: expected the post-merge hook to be invoked with git's argument vector, exactly one argument equal to "0", but the hook marker recorded "${markerLine}"${markerLine === "0|" ? " (zero arguments)" : ""}`);

      // Zero-git residual: read the durable journal ring on disk. Do not drive the
      // journal CLI through another runSd — the scenario-debt ledger forbids growing
      // residual runSd count. Component oracle covers CLI projection of seeded hooks.
      // End records omit command; pair begin+end by eventId the same way sd journal does.
      const journalRoot = journalDir(repoWorkspaceDir(fixture.repo.cwd));
      const journalRecords = readRecords(journalRoot);
      const byEvent = new Map<string, { begin?: { command?: string }; end?: JournalEndRecord }>();
      for (const record of journalRecords) {
        const group = byEvent.get(record.eventId) ?? {};
        if (record.type === "begin") {
          group.begin = record;
        } else if (record.type === "end") {
          group.end = record;
        }
        byEvent.set(record.eventId, group);
      }
      const pullOps = [...byEvent.values()].filter((group) => group.begin?.command === "pull" && group.end);
      assert.ok(
        pullOps.length >= 1,
        `AssertionError: expected a durable pull journal operation after the successful fast-forward (journalRoot=${journalRoot}, records=${journalRecords.length})`,
      );
      const recordedHooks = pullOps[pullOps.length - 1].end!.lifecycleHooks;
      assert.ok(Array.isArray(recordedHooks), "AssertionError: expected the durable pull journal end event to carry lifecycleHooks");
      const journalPostMerge = recordedHooks!.find((entry) => entry.hook === "post-merge");
      assert.ok(journalPostMerge, "AssertionError: expected the durable pull journal event to name the post-merge hook");
      assert.equal(journalPostMerge!.ran, true, "AssertionError: expected the durable journal post-merge entry to record ran true");
      assert.equal(journalPostMerge!.exitCode, 0, "AssertionError: expected the durable journal post-merge entry to record exitCode 0");

      // Swap in the failing hook and advance the remote again. The return leg is
      // the same kind of fast-forward pull, so it exercises the nonzero-exit
      // policy without a second repository.
      writeHook(fixture.ownHooksDir, "post-merge", buildHookErrorBody(fixture.markerPath));
      advanceUpstream(fixture.repo, fixture.upstreamDir, "base\nupstream\nsecond\n", "advance origin again");

      const failingPull = await fixture.repo.runSd(["pull"]);
      assert.equal(failingPull.status, 0, `setup: sd pull must succeed even when the post-merge hook exits nonzero: ${combineOutput(failingPull)}`);

      const failingEnvelope = parseEnvelope(failingPull.stdout);
      assert.equal(failingEnvelope.status, "ok", "AssertionError: expected the sd pull envelope status to remain ok when the post-merge hook exits nonzero");
      const failingHook = getHookEntry(failingEnvelope, "post-merge");
      assert.ok(failingHook, "AssertionError: expected the sd pull envelope data to carry a post-merge lifecycle hook entry with exitCode 3, but no hooks entry was present");
      assert.equal(failingHook!.ran, true, "AssertionError: expected the post-merge lifecycle hook entry to carry ran true when the hook exits nonzero");
      assert.equal(failingHook!.exitCode, 3, "AssertionError: expected the post-merge lifecycle hook entry to carry exitCode 3 when the hook exits nonzero");
      assert.ok(hasWarning(failingEnvelope), "AssertionError: expected the sd pull envelope to include a warning when the post-merge hook exits nonzero");
      const head = fixture.repo.git(["rev-parse", "HEAD"]).stdout.trim();
      const advancedRemoteHead = fixture.repo.gitIn(fixture.remoteDir, ["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(head, advancedRemoteHead, "AssertionError: expected HEAD to equal the new fast-forwarded tip after a nonzero-exit hook");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });
});
