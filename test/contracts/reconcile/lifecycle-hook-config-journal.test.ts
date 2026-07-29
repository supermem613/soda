import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { buildGitInterlockProvenanceRecord, readInterlockMeta, writeInterlockMeta } from "../../../src/git/interlockMeta.js";
import { repoWorkspaceDir } from "../../../src/workspace/paths.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

interface HookEntry {
  hook: string;
  ran?: boolean;
  exitCode?: number;
  skipped?: string;
}

interface Fixture {
  repo: RealSdRepo;
  scratchRoot: string;
  remoteDir: string;
  upstreamDir: string;
  markerPath: string;
}

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

function countMarkerLines(markerPath: string): number {
  if (!nodeFs.existsSync(markerPath)) {
    return 0;
  }
  return nodeFs.readFileSync(markerPath, "utf8").split(/\r?\n/).filter((line) => line.trim() !== "").length;
}

function parseEnvelope(stdout: string): Record<string, unknown> {
  return JSON.parse(stdout) as Record<string, unknown>;
}

function hookEntries(envelope: Record<string, unknown>): HookEntry[] {
  const data = envelope.data as { hooks?: HookEntry[] } | undefined;
  return Array.isArray(data?.hooks) ? data!.hooks! : [];
}

/** Advance the bare upstream by one commit so the next `sd pull` fast-forwards. */
function advanceUpstream(fixture: Fixture, content: string, message: string): void {
  nodeFs.writeFileSync(path.join(fixture.upstreamDir, "README.md"), content, "utf8");
  const add = fixture.repo.gitIn(fixture.upstreamDir, ["add", "README.md"]);
  assert.equal(add.status, 0, `setup: stage the upstream advance: ${add.stderr || add.stdout}`);
  const commit = fixture.repo.gitIn(fixture.upstreamDir, ["commit", "-qm", message]);
  assert.equal(commit.status, 0, `setup: commit the upstream advance: ${commit.stderr || commit.stdout}`);
  const push = fixture.repo.gitIn(fixture.upstreamDir, ["push", "-q", "origin", "main"]);
  assert.equal(push.status, 0, `setup: push the upstream advance: ${push.stderr || push.stdout}`);
}

async function createFixture(): Promise<Fixture> {
  const scratchRoot = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-hook-config-")));
  const remoteDir = path.join(scratchRoot, "remote.git");
  const upstreamDir = path.join(scratchRoot, "upstream");
  const markerPath = path.join(scratchRoot, "hook-marker.log");
  const repo = new RealSdRepo();
  try {
    repo.commit("README.md", "base\n", "seed");
    repo.git(["branch", "-M", "main"]);

    const remoteInit = repo.gitIn(scratchRoot, ["init", "--bare", "-b", "main", remoteDir]);
    assert.equal(remoteInit.status, 0, `setup: bare remote init: ${remoteInit.stderr || remoteInit.stdout}`);
    repo.git(["remote", "add", "origin", remoteDir]);

    const seedPush = await repo.runSd(["push"]);
    assert.equal(seedPush.status, 0, `setup: seed push: ${combineOutput(seedPush)}`);

    const clone = repo.gitIn(scratchRoot, ["clone", "-q", remoteDir, upstreamDir]);
    assert.equal(clone.status, 0, `setup: upstream clone: ${clone.stderr || clone.stdout}`);
    repo.gitIn(upstreamDir, ["config", "user.name", "upstream"]);
    repo.gitIn(upstreamDir, ["config", "user.email", "upstream@soda.test"]);

    const init = await repo.runSd(["init"]);
    assert.equal(init.status, 0, `setup: sd init: ${combineOutput(init)}`);

    const workspaceDir = repoWorkspaceDir(repo.cwd);
    writeInterlockMeta(workspaceDir, buildGitInterlockProvenanceRecord({
      repoRoot: repo.cwd,
      priorHooksPath: ".git/hooks",
      scope: "repo",
      generation: 1,
      capturedAt: new Date().toISOString(),
      currentConfig: "",
    }), "");
    const meta = readInterlockMeta(workspaceDir);
    assert.ok(meta, "setup: interlock metadata must exist before hook capture");

    const hookPath = path.join(meta!.resolvedHooksPath, "post-merge");
    nodeFs.writeFileSync(
      hookPath,
      `#!/usr/bin/env sh\nprintf '%s\\n' 'hook line' >> '${markerPath.replace(/'/g, "'\\''")}'\necho 'hook stdout marker'\n`,
      "utf8",
    );
    nodeFs.chmodSync(hookPath, 0o755);

    return { repo, scratchRoot, remoteDir, upstreamDir, markerPath };
  } catch (error) {
    repo.destroy();
    nodeFs.rmSync(scratchRoot, { recursive: true, force: true });
    throw error;
  }
}

describe("lifecycle hook config and journal", () => {
  it("runs the hook by default and records it in the journal with its exit code", async () => {
    const fixture = await createFixture();
    try {
      advanceUpstream(fixture, "base\nupstream one\n", "advance one");
      const pull = await fixture.repo.runSd(["pull"]);
      assert.equal(pull.status, 0, `setup: sd pull must succeed: ${combineOutput(pull)}`);

      const entry = hookEntries(parseEnvelope(pull.stdout)).find((e) => e.hook === "post-merge");
      assert.ok(entry, "AssertionError: expected the default config to leave the post-merge hook enabled");
      assert.equal(entry!.ran, true, "AssertionError: expected the post-merge hook to run under the default config");
      assert.equal(countMarkerLines(fixture.markerPath), 1, "AssertionError: expected the hook to have run exactly once");

      const journal = await fixture.repo.runSd(["journal", "--command", "pull", "--limit", "1"]);
      assert.equal(journal.status, 0, `setup: sd journal must succeed: ${combineOutput(journal)}`);
      const journalData = parseEnvelope(journal.stdout).data as { operations?: Array<Record<string, unknown>> };
      const events = journalData?.operations ?? [];
      assert.equal(events.length, 1, "setup: expected exactly one recorded pull event");
      const recorded = events[0].lifecycleHooks as HookEntry[] | undefined;
      assert.ok(
        Array.isArray(recorded),
        "AssertionError: expected the journal pull event to carry a lifecycleHooks array recording which hooks ran",
      );
      assert.equal(recorded!.length, 1, "AssertionError: expected the journal event to record exactly one lifecycle hook");
      assert.equal(recorded![0].hook, "post-merge", "AssertionError: expected the journal event to name the post-merge hook");
      assert.equal(recorded![0].ran, true, "AssertionError: expected the journal event to record that the hook ran");
      assert.equal(recorded![0].exitCode, 0, "AssertionError: expected the journal event to record the hook exit code");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("skips the hook when lifecycleHooks.enabled is set to false", async () => {
    const fixture = await createFixture();
    try {
      const set = await fixture.repo.runSd(["config", "set", "--workspace", "lifecycleHooks.enabled", "false"]);
      assert.equal(set.status, 0, `AssertionError: expected lifecycleHooks.enabled to be a settable config key: ${combineOutput(set)}`);

      advanceUpstream(fixture, "base\nupstream two\n", "advance two");
      const pull = await fixture.repo.runSd(["pull"]);
      assert.equal(pull.status, 0, `setup: sd pull must succeed: ${combineOutput(pull)}`);

      const entry = hookEntries(parseEnvelope(pull.stdout)).find((e) => e.hook === "post-merge");
      assert.ok(entry, "AssertionError: expected a post-merge entry reporting that config disabled the hook");
      assert.equal(entry!.ran, false, "AssertionError: expected ran false when lifecycleHooks.enabled is false");
      assert.equal(entry!.skipped, "config", "AssertionError: expected the skipped reason to be config");
      assert.equal(countMarkerLines(fixture.markerPath), 0, "AssertionError: expected the hook never to have run");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });

  it("reports lifecycleHooks.enabled through sd config list", async () => {
    const fixture = await createFixture();
    try {
      const list = await fixture.repo.runSd(["config", "list"]);
      assert.equal(list.status, 0, `setup: sd config list must succeed: ${combineOutput(list)}`);
      const rows = (parseEnvelope(list.stdout).data as Array<{ key?: string; value?: string }>) ?? [];
      const row = rows.find((r) => r.key === "lifecycleHooks.enabled");
      assert.ok(row, "AssertionError: expected sd config list to report lifecycleHooks.enabled");
      assert.equal(row!.value, "true", "AssertionError: expected lifecycleHooks.enabled to default to true");
    } finally {
      fixture.repo.destroy();
      nodeFs.rmSync(fixture.scratchRoot, { recursive: true, force: true });
    }
  });
});
