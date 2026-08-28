import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import type { JsonObject } from "../../src/domain/json.js";

import { TestRepo } from "./harness.js";

function gitIn(repo: TestRepo, cwd: string, args: string[]): { status: number; stdout: string; stderr: string } {
  return repo.runGitIn(cwd, args);
}

function initRemoteWorktree(repo: TestRepo, cwd: string, remote: string, branch: string): void {
  fs.mkdirSync(cwd, { recursive: true });
  assert.equal(gitIn(repo, cwd, ["init"]).status, 0);
  gitIn(repo, cwd, ["remote", "remove", "origin"]);
  assert.equal(gitIn(repo, cwd, ["remote", "add", "origin", remote]).status, 0);
  assert.equal(gitIn(repo, cwd, ["fetch", "-q", "origin", branch]).status, 0);
  const fetched = gitIn(repo, cwd, ["rev-parse", "FETCH_HEAD"]).stdout.trim();
  assert.ok(fetched, "fetch must provide FETCH_HEAD");
  assert.equal(gitIn(repo, cwd, ["reset", "--hard", fetched]).status, 0);
}

function writeDefaultBinding(repo: TestRepo, remote: string, remoteBranch: string): void {
  const streamsPath = path.join(repo.workspaceRepoDir(), "streams.json");
  const wtName = path.basename(repo.workspaceWorktreeDir());
  const reg = fs.existsSync(streamsPath)
    ? (/* SAFETY: asserted as { schemaVersion?: number; streams?: Record<string, { name?: string; createdAt?: string; remote?: string; remoteBranch?: string }>; current?: Record<string, string>; defaultBranch?: string; }. */ JSON.parse(fs.readFileSync(streamsPath, "utf8")) as {
        schemaVersion?: number;
        streams?: Record<string, { name?: string; createdAt?: string; remote?: string; remoteBranch?: string }>;
        current?: Record<string, string>;
        defaultBranch?: string;
      })
    : { schemaVersion: 4, streams: {}, current: {}, defaultBranch: "main" };
  reg.schemaVersion = 4;
  reg.streams ??= {};
  reg.current ??= {};
  reg.defaultBranch ??= "main";
  reg.current[wtName] = "default";
  reg.streams.default ??= { name: "default", createdAt: new Date(0).toISOString() };
  reg.streams.default.remote = remote;
  reg.streams.default.remoteBranch = remoteBranch;
  fs.writeFileSync(streamsPath, JSON.stringify(reg));
}

// Advance origin/main by one commit from a second clone, leaving the local
// repo one commit behind. Returns the tips so the test can prove which refs
// move and which stay put.
async function makeRemoteAhead(
  repo: TestRepo,
  tmp: string,
): Promise<{ localTip: string; remoteTip: string; remote: string }> {
  const remote = path.join(tmp, "remote.git");
  assert.equal(gitIn(repo, tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
  repo.runGit(["remote", "remove", "origin"]);
  assert.equal(repo.runGit(["remote", "add", "origin", remote]).status, 0);
  assert.equal(repo.runGit(["push", "-q", "origin", "main"]).status, 0);

  assert.equal((await repo.runSdRaw(["opened"])).status, 0, "workspace must initialize before binding");
  writeDefaultBinding(repo, "origin", "main");
  const localTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();

  const up = path.join(tmp, "up");
  initRemoteWorktree(repo, up, remote, "main");
  gitIn(repo, up, ["config", "user.email", "u@t"]);
  gitIn(repo, up, ["config", "user.name", "u"]);
  fs.writeFileSync(path.join(up, "conf.txt"), "REMOTE\n");
  gitIn(repo, up, ["add", "conf.txt"]);
  gitIn(repo, up, ["commit", "-qm", "remote edit"]);
  assert.equal(gitIn(repo, up, ["push", "-q", "origin", "HEAD:main"]).status, 0);
  const remoteTip = gitIn(repo, up, ["rev-parse", "HEAD"]).stdout.trim();

  return { localTip, remoteTip, remote };
}

describe("sd pull -e", () => {
  it("advances the remote-tracking ref but leaves HEAD and the worktree untouched", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-pull-fetch-only-")));
    try {
      const { localTip, remoteTip } = await makeRemoteAhead(repo, tmp);
      assert.notEqual(localTip, remoteTip, "precondition: remote is ahead of local");

      const worktreeBefore = fs.readFileSync(path.join(repo.cwd, "conf.txt"), "utf8");

      const res = await repo.runSdRaw(["pull", "-e"]);
      assert.equal(res.status, 0, res.stderr || res.stdout);
      const record = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(res.stdout) as { data: Array<JsonObject> }).data[0]!;

      assert.equal(record.status, "fetched");
      assert.equal(record.fetched, remoteTip, "reports the fetched remote tip");
      assert.equal(record.worktreeUpdated, false);
      assert.equal(record.published, false);
      assert.equal(record.behind, 1);

      const trackingTip = repo.runGit(["rev-parse", "refs/remotes/origin/main"]).stdout.trim();
      assert.equal(trackingTip, remoteTip, "remote-tracking ref moved to the remote tip");

      const headAfter = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(headAfter, localTip, "local HEAD is unchanged");

      const worktreeAfter = fs.readFileSync(path.join(repo.cwd, "conf.txt"), "utf8");
      assert.equal(worktreeAfter, worktreeBefore, "the working tree is not advanced");
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("reports up-to-date without mutating anything when already at the remote tip", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-pull-fetch-only-utd-")));
    try {
      const remote = path.join(tmp, "remote.git");
      assert.equal(gitIn(repo, tmp, ["init", "--bare", "-b", "main", remote]).status, 0);
      repo.runGit(["remote", "remove", "origin"]);
      assert.equal(repo.runGit(["remote", "add", "origin", remote]).status, 0);
      assert.equal(repo.runGit(["push", "-q", "origin", "main"]).status, 0);
      assert.equal((await repo.runSdRaw(["opened"])).status, 0);
      writeDefaultBinding(repo, "origin", "main");
      const tip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const res = await repo.runSdRaw(["pull", "-e"]);
      assert.equal(res.status, 0, res.stderr || res.stdout);
      const record = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(res.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(record.fetched, tip);
      assert.equal(record.behind, 0);
      assert.equal(record.worktreeUpdated, false);
      assert.equal(record.published, false);
      assert.equal(repo.runGit(["rev-parse", "HEAD"]).stdout.trim(), tip, "HEAD unchanged");
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
