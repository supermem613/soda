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
  const init = gitIn(repo, cwd, ["init"]);
  assert.equal(init.status, 0, `git init in ${cwd}: ${init.stderr || init.stdout}`);
  gitIn(repo, cwd, ["remote", "remove", "origin"]);
  const addRemote = gitIn(repo, cwd, ["remote", "add", "origin", remote]);
  assert.equal(addRemote.status, 0, `git remote add origin in ${cwd}: ${addRemote.stderr || addRemote.stdout}`);
  const fetch = gitIn(repo, cwd, ["fetch", "-q", "origin", branch]);
  assert.equal(fetch.status, 0, `git fetch origin ${branch} in ${cwd}: ${fetch.stderr || fetch.stdout}`);
  const fetched = gitIn(repo, cwd, ["rev-parse", "FETCH_HEAD"]).stdout.trim();
  assert.ok(fetched, "fetch must provide FETCH_HEAD");
  const reset = gitIn(repo, cwd, ["reset", "--hard", fetched]);
  assert.equal(reset.status, 0, `git reset --hard ${fetched} in ${cwd}: ${reset.stderr || reset.stdout}`);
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

/**
 * Build a bound default-stream divergence whose two sides add DISJOINT files.
 * The union of an append-only / disjoint-path divergence has zero conflicts, so
 * there is nothing for the user to resolve. This mirrors the eidos por/trace
 * workflow where each machine appends distinct files and then runs `sd sync`.
 */
async function makeCleanUnionDivergence(
  repo: TestRepo,
  tmp: string,
): Promise<{ localTip: string; remoteTip: string; remote: string; up: string }> {
  const remote = path.join(tmp, "remote.git");
  const initBare = gitIn(repo, tmp, ["init", "--bare", "-b", "main", remote]);
  assert.equal(initBare.status, 0, `git init --bare ${remote}: ${initBare.stderr || initBare.stdout}`);
  repo.runGit(["remote", "remove", "origin"]);
  const addOrigin = repo.runGit(["remote", "add", "origin", remote]);
  assert.equal(addOrigin.status, 0, `git remote add origin ${remote}: ${addOrigin.stderr || addOrigin.stdout}`);
  const pushMain = repo.runGit(["push", "-q", "origin", "main"]);
  assert.equal(pushMain.status, 0, `git push origin main: ${pushMain.stderr || pushMain.stdout}`);

  assert.equal((await repo.runSdRaw(["opened"])).status, 0, "workspace must initialize before binding the default stream");
  writeDefaultBinding(repo, "origin", "main");

  // Local side adds a file the remote never sees.
  await repo.open("add", ["feature-a.txt"], { content: "A\n" });
  const submitLocal = await repo.runSdRaw(["submit", "-d", "local add feature-a"]);
  assert.equal(submitLocal.status, 0, `sd submit local add: ${submitLocal.stderr || submitLocal.stdout}`);
  const localTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();

  // Remote side adds a DIFFERENT file at the shared base: a disjoint divergence.
  const up = path.join(tmp, "up");
  initRemoteWorktree(repo, up, remote, "main");
  gitIn(repo, up, ["config", "user.email", "u@t"]);
  gitIn(repo, up, ["config", "user.name", "u"]);
  fs.writeFileSync(path.join(up, "feature-b.txt"), "B\n");
  gitIn(repo, up, ["add", "feature-b.txt"]);
  gitIn(repo, up, ["commit", "-qm", "remote add feature-b"]);
  const pushRemote = gitIn(repo, up, ["push", "-q", "origin", "HEAD:main"]);
  assert.equal(pushRemote.status, 0, `git push origin HEAD:main in ${up}: ${pushRemote.stderr || pushRemote.stdout}`);
  const remoteTip = gitIn(repo, up, ["rev-parse", "HEAD"]).stdout.trim();

  return { localTip, remoteTip, remote, up };
}

function openedFileCount(openedStdout: string): number {
  const data = (/* SAFETY: asserted as { data: { changelists: Array<{ files?: unknown[] }> } }. */ JSON.parse(openedStdout) as { data: { changelists: Array<{ files?: unknown[] }> } }).data;
  return data.changelists.reduce((n, cl) => n + (cl.files?.length ?? 0), 0);
}

describe("sd sync clean-union divergence finalizes without opening files", () => {
  it("converges and publishes a zero-conflict union, leaving no opened files", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sync-clean-union-")));
    try {
      const { localTip, remoteTip, remote, up } = await makeCleanUnionDivergence(repo, tmp);

      const sync = await repo.runSdRaw(["sync"]);
      assert.equal(sync.status, 0, sync.stderr || sync.stdout);
      const syncRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(sync.stdout) as { data: Array<JsonObject> }).data[0]!;

      // Forensics: the journal must capture WHICH incoming file the sync
      // integrated, so a later investigator can reconstruct what changed from
      // `sd journal` alone. The reported symptom was an incoming-only add
      // (feature-b.txt) surfacing in the worktree, so the sync event detail
      // must name it. Assert on the serialized detail so the fix is free to
      // choose the field, but cannot omit the path.
      const journal = await repo.runSdRaw(["journal", "-c", "sync", "-m", "1"]);
      assert.equal(journal.status, 0, journal.stderr || journal.stdout);
      const op = (/* SAFETY: asserted as { data: { operations: Array<{ detail?: unknown }> } }. */ JSON.parse(journal.stdout) as { data: { operations: Array<{ detail?: unknown }> } }).data.operations[0]!;
      assert.match(
        JSON.stringify(op.detail ?? {}),
        /feature-b\.txt/,
        `journal must record the integrated incoming path: ${JSON.stringify(op.detail)}`,
      );

      // A zero-conflict union has nothing to resolve, so sync must fully
      // converge and publish in one step, not defer to `sd continue`.
      assert.equal(syncRecord.published, true, `sync must publish the converged tip: ${JSON.stringify(syncRecord)}`);

      // The reported symptom: after sync the incoming disjoint file must NOT be
      // left dangling as an auto-discovered add in the default changelist.
      const opened = await repo.runSdRaw(["opened"]);
      assert.equal(opened.status, 0, opened.stderr || opened.stdout);
      assert.equal(
        openedFileCount(opened.stdout),
        0,
        `sync must leave a clean worktree, but files are opened: ${opened.stdout}`,
      );

      // HEAD advanced to a two-parent merge commit carrying both disjoint adds.
      const newTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.notEqual(newTip, localTip, "sync must advance HEAD past the local tip");
      const parents = repo.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.equal(parents.length, 2, "sync finalizes a two-parent union commit");
      assert.ok(parents.includes(localTip) && parents.includes(remoteTip), "both sides are preserved");
      assert.equal(repo.runGit(["show", `${newTip}:feature-a.txt`]).stdout, "A\n");
      assert.equal(repo.runGit(["show", `${newTip}:feature-b.txt`]).stdout, "B\n");

      // The converged tip is published to the bound remote.
      assert.equal(gitIn(repo, up, ["fetch", "-q", "origin", "main"]).status, 0);
      const published = gitIn(repo, up, ["rev-parse", "FETCH_HEAD"]).stdout.trim();
      assert.equal(published, newTip, `converged tip should publish to ${remote}`);
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("pull finalizes a zero-conflict union locally without publishing or opening files", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-pull-clean-union-")));
    try {
      const { localTip, remoteTip, up } = await makeCleanUnionDivergence(repo, tmp);

      const pull = await repo.runSdRaw(["pull"]);
      const head = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const parents = repo.runGit(["rev-list", "--parents", "-n", "1", head]).stdout.trim().split(/\s+/).slice(1);
      const opened = await repo.runSdRaw(["opened"]);
      assert.equal(gitIn(repo, up, ["fetch", "-q", "origin", "main"]).status, 0);
      const remoteAfterPull = gitIn(repo, up, ["rev-parse", "FETCH_HEAD"]).stdout.trim();

      assert.deepEqual(
        {
          pullExit: pull.status,
          headAdvanced: head !== localTip,
          parents: new Set(parents),
          opened: openedFileCount(opened.stdout),
          remoteAfterPull,
        },
        {
          pullExit: 0,
          headAdvanced: true,
          parents: new Set([localTip, remoteTip]),
          opened: 0,
          remoteAfterPull: remoteTip,
        },
        `clean pull must finalize locally without publishing: ${pull.stderr || pull.stdout}`,
      );
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

});
