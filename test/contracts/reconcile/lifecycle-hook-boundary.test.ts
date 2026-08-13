import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { buildGitInterlockProvenanceRecord, readInterlockMeta, writeInterlockMeta } from "../../../src/git/interlockMeta.js";
import { readRecords } from "../../../src/journal/log.js";
import { journalDir } from "../../../src/journal/paths.js";
import type { JournalEndRecord } from "../../../src/journal/types.js";
import { repoWorkspaceDir } from "../../../src/workspace/paths.js";
import {
  materializeHookAdvanceBare,
  writeOriginRemote,
  type HookAdvanceSeedMeta,
} from "../git/plain-seed.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

interface HookBoundaryFixture {
  repo: RealSdRepo;
  scratchRoot: string;
  remoteDir: string;
  advances: HookAdvanceSeedMeta;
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


function buildHookBody(markerPath: string): string {
  return `#!/usr/bin/env sh\nprintf '%s\\n' "$#|$1" >> '${markerPath.replace(/'/g, "'\\''")}'\necho 'hook stdout marker'\n`;
}


/** SETUP: bind default stream to origin/main without a seed push. */
function plantDefaultStreamBoundToOrigin(repo: RealSdRepo, tipSha: string): void {
  const streamsPath = path.join(repo.cwd, ".sd", "streams.json");
  nodeFs.writeFileSync(
    streamsPath,
    `${JSON.stringify(
      {
        schemaVersion: 4,
        streams: {
          default: {
            name: "default",
            createdAt: "1970-01-01T00:00:00.000Z",
            remote: "origin",
            remoteBranch: "main",
            lastPushedTip: tipSha,
          },
        },
        current: { main: "default" },
        defaultBranch: "main",
      },
      null,
      2,
    )}\n`,
  );
  const wtDir = path.join(repo.cwd, ".sd", "worktrees", "main");
  nodeFs.mkdirSync(path.join(wtDir, "carry-guard"), { recursive: true });
  nodeFs.writeFileSync(
    path.join(wtDir, "state.json"),
    `${JSON.stringify(
      {
        version: 1,
        lastKnownHEAD: tipSha,
        lastReconcileAt: "1970-01-01T00:00:00.000Z",
      },
      null,
      2,
    )}\n`,
  );
}


async function createHookBoundaryFixture(): Promise<HookBoundaryFixture> {
  const scratchRoot = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-hook-boundary-")));
  const remoteDir = path.join(scratchRoot, "remote.git");
  // Zero-git seed: plain tip locally; bare origin already at advance1 with
  // advance2 objects present for a later FS ref move (no add/commit/push).
  const repo = new RealSdRepo({ seed: "plain" });

  try {
    const advances = materializeHookAdvanceBare(remoteDir);
    writeOriginRemote(repo.cwd, remoteDir);

    // Adopt once via RealSdRepo so the first PRODUCT pull does not pay a second
    // initializeOrAdopt. Workspace must exist before planting interlock/hooks.
    await repo.adopt();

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
    // Bind before PRODUCT pull so the first pull does not pay stream/origin discovery.
    plantDefaultStreamBoundToOrigin(repo, repo.headSha());

    return { repo, scratchRoot, remoteDir, advances, markerPath, ownHooksDir };
  } catch (error) {
    repo.destroy();
    nodeFs.rmSync(scratchRoot, { recursive: true, force: true });
    throw error;
  }
}

describe("lifecycle hook boundary", () => {
  // One fast-forward PRODUCT pull is the post-merge boundary. Nonzero-exit
  // warning policy is shared envelope mapping covered on checkout boundary.
  it("runs the repo's own post-merge hook exactly once and reports it in JSON", async () => {
    const fixture = await createHookBoundaryFixture();
    try {
      const localHead = fixture.repo.headSha();
      const remoteHead = fixture.repo.headShaIn(fixture.remoteDir);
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

      // Nonzero-exit-as-warning is covered on the post-checkout boundary
      // (lifecycle-hook-checkout-boundary). A second PRODUCT pull here only
      // re-paid the same envelope policy on the exclusive wall.
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });
});
