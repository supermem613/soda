import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import type { JsonObject } from "../../src/domain/json.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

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

function asArray<T>(value: T | T[] | undefined): T[] {
  if (value === undefined) {
    return [];
  }
  return Array.isArray(value) ? value : [value];
}

async function makeBoundDefaultDivergence(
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

  await repo.open("edit", ["conf.txt"], { content: "LOCAL\n" });
  const submitLocal = await repo.runSdRaw(["submit", "-d", "local edit"]);
  assert.equal(submitLocal.status, 0, `sd submit local edit: ${submitLocal.stderr || submitLocal.stdout}`);
  const localTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();

  const up = path.join(tmp, "up");
  initRemoteWorktree(repo, up, remote, "main");
  gitIn(repo, up, ["config", "user.email", "u@t"]);
  gitIn(repo, up, ["config", "user.name", "u"]);
  fs.writeFileSync(path.join(up, "conf.txt"), "REMOTE\n");
  gitIn(repo, up, ["add", "conf.txt"]);
  gitIn(repo, up, ["commit", "-qm", "remote edit"]);
  const pushRemote = gitIn(repo, up, ["push", "-q", "origin", "HEAD:main"]);
  assert.equal(pushRemote.status, 0, `git push origin HEAD:main in ${up}: ${pushRemote.stderr || pushRemote.stdout}`);
  const remoteTip = gitIn(repo, up, ["rev-parse", "HEAD"]).stdout.trim();

  return { localTip, remoteTip, remote, up };
}

describe("bound default-stream divergence repair", () => {
  it("previews and records a durable pull repair with rich journal detail", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-default-bind-pull-")));
    try {
      const { localTip, remoteTip } = await makeBoundDefaultDivergence(repo, tmp);

      const preview = await repo.runSdRaw(["pull", "-n"]);
      assert.equal(preview.status, 0, preview.stderr || preview.stdout);
      const previewRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(preview.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(previewRecord.status, "preview");
      assert.equal(previewRecord.branch, "main");
      assert.equal(previewRecord.branchTarget, "main");
      assert.equal(previewRecord.bindingRemote, "origin");
      assert.equal(previewRecord.bindingRemoteBranch, "main");
      assert.equal(previewRecord.current, localTip);
      assert.equal(previewRecord.incoming, remoteTip);
      assert.equal(previewRecord.ahead, 1);
      assert.equal(previewRecord.behind, 1);
      assert.equal(runtimeTypeName(previewRecord.mergeBase), "string");
      assert.deepEqual(asArray(/* SAFETY: asserted as string | string[] | undefined. */ previewRecord.conflictPath as string | string[] | undefined), ["conf.txt"]);
      assert.match(String(previewRecord.publishPlan ?? ""), /sd continue/i);

      const pull = await repo.runSdRaw(["pull"]);
      assert.equal(pull.status, 0, pull.stderr || pull.stdout);
      const pullRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(pull.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(pullRecord.status, "conflicted");
      assert.equal(pullRecord.bindingRemote, "origin");
      assert.equal(pullRecord.bindingRemoteBranch, "main");
      assert.equal(pullRecord.current, localTip);
      assert.equal(pullRecord.incoming, remoteTip);
      assert.equal(pullRecord.reason, "default-stream-binding-diverged");
      assert.equal(pullRecord.worktreeUpdated, true, JSON.stringify(pullRecord));
      assert.equal(pullRecord.published, false);
      const transactionId = String(pullRecord.transactionId ?? "");
      assert.ok(transactionId.length > 0, "pull should surface the durable transaction id");
      assert.deepEqual(asArray(/* SAFETY: asserted as string | string[] | undefined. */ pullRecord.conflictPath as string | string[] | undefined), ["conf.txt"]);

      const markered = fs.readFileSync(path.join(repo.cwd, "conf.txt"), "utf8");
      assert.equal((markered.match(/<{7}/g) ?? []).length, 1, "pull writes a single-level conflict view");
      assert.match(markered, /LOCAL/);
      assert.match(markered, /REMOTE/);

      const journal = await repo.runSdRaw(["journal", "-c", "pull", "-m", "1"]);
      assert.equal(journal.status, 0, journal.stderr || journal.stdout);
      const operation = (/* SAFETY: asserted as { data: { operations: Array<{ detail?: JsonObject }> } }. */ JSON.parse(journal.stdout) as { data: { operations: Array<{ detail?: JsonObject }> } }).data.operations[0]!;
      assert.equal(operation.detail?.status, "conflicted");
      assert.equal(operation.detail?.reason, "default-stream-binding-diverged");
      assert.equal(operation.detail?.current, localTip);
      assert.equal(operation.detail?.incoming, remoteTip);
      assert.equal(operation.detail?.bindingRemote, "origin");
      assert.equal(operation.detail?.bindingRemoteBranch, "main");
      assert.equal(operation.detail?.transactionId, transactionId);
      assert.deepEqual(asArray(/* SAFETY: asserted as string | string[] | undefined. */ operation.detail?.conflictPath as string | string[] | undefined), ["conf.txt"]);

      assert.equal((await repo.runSdRaw(["resolve", "conf.txt", "-a", "origin/main"])).status, 0);
      const cont = await repo.runSdRaw(["continue"]);
      assert.equal(cont.status, 0, cont.stderr || cont.stdout);

      const newTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const parents = repo.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.equal(parents.length, 2, "continue finalizes a two-parent repair commit");
      assert.ok(parents.includes(localTip), "local tip is preserved");
      assert.ok(parents.includes(remoteTip), "remote tip is preserved");
      assert.equal(repo.runGit(["show", `${newTip}:conf.txt`]).stdout, "REMOTE\n");
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("previews sync publish intent and publishes the repaired merge on continue", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-default-bind-sync-")));
    try {
      const { localTip, remoteTip, remote, up } = await makeBoundDefaultDivergence(repo, tmp);

      const preview = await repo.runSdRaw(["sync", "-n"]);
      assert.equal(preview.status, 0, preview.stderr || preview.stdout);
      const previewRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(preview.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(previewRecord.status, "preview");
      assert.match(String(previewRecord.publishPlan ?? ""), /publish/i);
      assert.deepEqual(asArray(/* SAFETY: asserted as string | string[] | undefined. */ previewRecord.conflictPath as string | string[] | undefined), ["conf.txt"]);

      const sync = await repo.runSdRaw(["sync"]);
      assert.equal(sync.status, 0, sync.stderr || sync.stdout);
      const syncRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(sync.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(syncRecord.status, "conflicted");
      assert.equal(syncRecord.published, false);
      assert.equal(syncRecord.current, localTip);
      assert.equal(syncRecord.incoming, remoteTip);

      assert.equal((await repo.runSdRaw(["resolve", "conf.txt", "-a", "origin/main"])).status, 0);
      const cont = await repo.runSdRaw(["continue"]);
      assert.equal(cont.status, 0, cont.stderr || cont.stdout);
      const contRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(cont.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(contRecord.status, "synced");
      assert.equal(contRecord.pushed, true);

      const newTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const parents = repo.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.equal(parents.length, 2, "sync continue finalizes a two-parent repair commit");
      assert.ok(parents.includes(localTip) && parents.includes(remoteTip), "both repair tips are preserved");
      assert.equal(repo.runGit(["show", `${newTip}:conf.txt`]).stdout, "REMOTE\n");

      assert.equal(gitIn(repo, up, ["fetch", "-q", "origin", "main"]).status, 0);
      const published = gitIn(repo, up, ["rev-parse", "FETCH_HEAD"]).stdout.trim();
      assert.equal(published, newTip, `repair should publish to ${remote}`);
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
