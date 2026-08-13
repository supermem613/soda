import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { buildGitInterlockProvenanceRecord, readInterlockMeta, writeInterlockMeta } from "../../../src/git/interlockMeta.js";
import { initializeOrAdopt } from "../../../src/workspace/initialize.js";
import { repoWorkspaceDir } from "../../../src/workspace/paths.js";
import { mutateStreams } from "../../../src/workspace/streams.js";
import { applyHookCheckoutStreamTip } from "./plain-seed.js";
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
  return `#!/usr/bin/env sh\nprintf '%s\\n' "$#|$1|$2|$3" >> '${markerPath.replace(/'/g, "'\\''")}'\nprintf '%s\\n' "$#|$1|$2|$3"\n`;
}

function buildHookErrorBody(markerPath: string): string {
  return `#!/usr/bin/env sh\nprintf '%s\\n' "$#|$1|$2|$3" >> '${markerPath.replace(/'/g, "'\\''")}'\nprintf '%s\\n' "$#|$1|$2|$3" >&2\nexit 3\n`;
}

/**
 * Plant a named stream at the plain-seed tip without `sd stream` (SETUP).
 * Mirrors post-create on-disk shape: streams.json, refs/sd/streams/<name>,
 * detached HEAD at the fork tip, and worktrees/main/state.json.
 */
function plantStreamAtPlainTip(repo: RealSdRepo, streamName: string): string {
  const mainOid = nodeFs.readFileSync(path.join(repo.cwd, ".git", "refs", "heads", "main"), "utf8").trim();
  assert.match(mainOid, /^[0-9a-f]{40}$/, "setup: plain seed must expose main tip");
  const streamsPath = path.join(repo.cwd, ".sd", "streams.json");
  nodeFs.writeFileSync(
    streamsPath,
    `${JSON.stringify(
      {
        schemaVersion: 4,
        streams: {
          default: { name: "default", createdAt: "1970-01-01T00:00:00.000Z" },
          [streamName]: {
            name: streamName,
            createdAt: "1970-01-01T00:00:00.000Z",
            tip: mainOid,
          },
        },
        current: { main: streamName },
        defaultBranch: "main",
      },
      null,
      2,
    )}\n`,
  );
  const streamRefDir = path.join(repo.cwd, ".git", "refs", "sd", "streams");
  nodeFs.mkdirSync(streamRefDir, { recursive: true });
  nodeFs.writeFileSync(path.join(streamRefDir, streamName), `${mainOid}\n`);
  nodeFs.writeFileSync(path.join(repo.cwd, ".git", "HEAD"), `${mainOid}\n`);
  const wtDir = path.join(repo.cwd, ".sd", "worktrees", "main");
  nodeFs.mkdirSync(path.join(wtDir, "carry-guard"), { recursive: true });
  nodeFs.writeFileSync(
    path.join(wtDir, "state.json"),
    `${JSON.stringify(
      {
        version: 1,
        lastKnownHEAD: mainOid,
        lastReconcileAt: "1970-01-01T00:00:00.000Z",
      },
      null,
      2,
    )}\n`,
  );
  return mainOid;
}

/**
 * Advance the current stream by one prebuilt commit without `sd submit` or git.
 *
 * Objects/index/stream.txt come from hook-checkout-stream-seed. Stream metadata
 * tip must move with the git ref or soda treats the return switch as a no-op
 * and skips post-checkout.
 */
async function createStreamCommit(repo: RealSdRepo, streamName: string): Promise<string> {
  const before = repo.headSha();
  const meta = applyHookCheckoutStreamTip(repo.cwd, streamName);
  assert.notEqual(
    meta.streamTip,
    before,
    "setup: the stream commit must move HEAD, otherwise the later switch cannot move it back",
  );
  assert.equal(repo.headSha(), meta.streamTip, "setup: HEAD must land on the prebuilt stream tip");
  await mutateStreams(path.join(repo.cwd, ".sd"), (state) => {
    const stream = state.streams[streamName];
    assert.ok(stream, `setup: stream ${streamName} must exist before tip advance`);
    stream.tip = meta.streamTip;
  });
  return meta.streamTip;
}

async function createHookBoundaryFixture(options: { hookBody?: string | ((markerPath: string) => string) } = {}): Promise<HookBoundaryFixture> {
  const scratchRoot = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-hook-checkout-boundary-")));
  // Plain seed already has README.md "base\n" on main — skip commit + branch -M SETUP.
  const repo = new RealSdRepo({ seed: "plain" });

  try {
    // Adopt without runSd init — plain seed is already a git repo; sd init would
    // re-run git init SETUP for no contract gain.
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
  // Both halves of this boundary ride ONE fixture and ONE stream, because a
  // moving switch out and a moving switch back are a single state progression.
  // Rebuilding the repo to change one hook body cost a second sd init, a second
  // stream creation and a second stream commit, none of which the assertions
  // observe. The nonzero-exit half runs first so it still ends on the default
  // branch, which is what its HEAD assertion is about.
  it("runs the repo's own post-checkout hook exactly once per moving switch, with git's argument contract, and treats a nonzero exit as a warning", async () => {
    const fixture = await createHookBoundaryFixture({
      hookBody: (markerPath) => buildHookErrorBody(markerPath),
    });
    try {
      const initialHead = fixture.repo.headSha();
      assert.ok(initialHead, "setup: the fixture repo must have a current HEAD before creating the stream");

      // SETUP: plant stream alpha at the plain tip — no sd stream create (saves ~1.4s).
      const plantedTip = plantStreamAtPlainTip(fixture.repo, "alpha");
      assert.equal(plantedTip, initialHead, "setup: planted stream must fork from the current commit");
      assert.equal(fixture.repo.headSha(), initialHead, "setup: plant keeps HEAD at the fork tip");

      await createStreamCommit(fixture.repo, "alpha");

      nodeFs.rmSync(fixture.markerPath, { force: true });
      const stream = await fixture.repo.runSd(["stream", "default"]);

      assert.equal(stream.status, 0, `setup: sd stream default must succeed even when the post-checkout hook exits nonzero: ${combineOutput(stream)}`);
      const errorEnvelope = parseEnvelope(stream.stdout);
      assert.equal(errorEnvelope.status, "ok", "AssertionError: expected the sd stream envelope status to remain ok when the post-checkout hook exits nonzero");
      const failingHook = getHookEntry(errorEnvelope, "post-checkout");
      assert.ok(failingHook, "AssertionError: expected the sd stream envelope data to carry a post-checkout lifecycle hook entry with exitCode 3, but no hooks entry was present");
      assert.equal(failingHook!.ran, true, "AssertionError: expected the post-checkout lifecycle hook entry to carry ran true when the hook exits nonzero");
      assert.equal(failingHook!.exitCode, 3, "AssertionError: expected the post-checkout lifecycle hook entry to carry exitCode 3 when the hook exits nonzero");
      // FS HEAD file: "ref: refs/heads/main" — no symbolic-ref BOUNDARY spawn.
      const headText = nodeFs.readFileSync(path.join(fixture.repo.cwd, ".git", "HEAD"), "utf8").trim();
      assert.equal(
        headText,
        "ref: refs/heads/main",
        "AssertionError: expected HEAD to remain attached to the default branch after a nonzero-exit post-checkout hook",
      );

      // Swap in the succeeding hook and switch back. The return leg is the same
      // kind of moving checkout, so it exercises the run-once and argument
      // contract without a second repository.
      writeHook(fixture.ownHooksDir, "post-checkout", buildHookBody(fixture.markerPath));
      nodeFs.rmSync(fixture.markerPath, { force: true });
      const previousHead = fixture.repo.headSha();
      const movingSwitch = await fixture.repo.runSd(["stream", "alpha"]);

      const envelope = parseEnvelope(movingSwitch.stdout);
      const postCheckout = getHookEntry(envelope, "post-checkout");
      assert.ok(postCheckout, "AssertionError: expected the sd stream envelope data to carry a post-checkout lifecycle hook entry with ran true and exitCode 0, but no hooks entry was present");
      assert.equal(postCheckout!.ran, true, "AssertionError: expected the post-checkout lifecycle hook entry to carry ran true");
      assert.equal(postCheckout!.exitCode, 0, "AssertionError: expected the post-checkout lifecycle hook entry to carry exitCode 0");
      assert.equal(typeof postCheckout!.durationMs, "number", "AssertionError: expected the post-checkout lifecycle hook entry to carry a numeric durationMs");
      assert.equal(countMarkerLines(fixture.markerPath), 1, "AssertionError: expected the post-checkout hook marker file to contain exactly one line");

      const newHead = fixture.repo.headSha();
      const markerLine = readMarkerLine(fixture.markerPath).trim();
      // git's post-checkout contract is exactly three arguments: the previous
      // HEAD, the new HEAD, and a flag that is "1" for a branch checkout. A hook
      // that inspects the third argument misbehaves without it.
      const [recordedArgCount, ...recordedArgs] = markerLine.split("|");
      assert.equal(recordedArgCount, "3", "AssertionError: expected the post-checkout hook marker line to record an argument count of 3");
      assert.deepStrictEqual(recordedArgs, [previousHead, newHead, "1"], "AssertionError: expected the post-checkout hook marker line to record [previousHead, newHead, \"1\"]");
      assert.ok(
        typeof postCheckout!.outputPreview === "string" && (postCheckout!.outputPreview as string).includes(`3|${previousHead}|${newHead}|1`),
        "AssertionError: expected the post-checkout lifecycle hook entry outputPreview to include the hook's printed marker",
      );
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });
});
