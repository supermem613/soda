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

function remoteBranchSha(repo: TestRepo, remote: string, branch: string): string {
  const result = gitIn(repo, repo.cwd, ["ls-remote", remote, `refs/heads/${branch}`]);
  assert.equal(result.status, 0, `git ls-remote ${remote} ${branch}: ${result.stderr || result.stdout}`);
  const sha = result.stdout.trim().split(/\s+/, 1)[0] ?? "";
  assert.ok(sha, `${remote} must contain refs/heads/${branch}`);
  return sha;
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

async function makeBoundDefaultStream(repo: TestRepo, tmp: string): Promise<{ remote: string; localTip: string }> {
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

  const localTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
  return { remote, localTip };
}

describe("default-stream divergence repair", () => {
  it("refuses repair on non-default branches and detached HEAD without mutating or publishing", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-repair-branch-safety-")));
    try {
      const { remote, localTip } = await makeBoundDefaultStream(repo, tmp);
      const remoteTipBefore = remoteBranchSha(repo, remote, "main");

      const branchCreate = gitIn(repo, repo.cwd, ["update-ref", "refs/heads/feature", localTip]);
      assert.equal(branchCreate.status, 0, branchCreate.stderr || branchCreate.stdout);
      const branchCheckout = gitIn(repo, repo.cwd, ["checkout", "feature"]);
      assert.equal(branchCheckout.status, 0, branchCheckout.stderr || branchCheckout.stdout);
      const branchRepair = await repo.runSdRaw(["repair"]);
      assert.equal(branchRepair.status, 0, branchRepair.stderr || branchRepair.stdout);
      const branchRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(branchRepair.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(branchRecord.status, "refused");
      assert.equal(branchRecord.reason, "branch-safety");
      assert.equal(repo.runGit(["rev-parse", "HEAD"]).stdout.trim(), localTip);
      assert.equal(remoteBranchSha(repo, remote, "main"), remoteTipBefore);

      const detach = gitIn(repo, repo.cwd, ["checkout", "--detach", localTip]);
      assert.equal(detach.status, 0, detach.stderr || detach.stdout);
      const detachedRepair = await repo.runSdRaw(["repair"]);
      assert.equal(detachedRepair.status, 0, detachedRepair.stderr || detachedRepair.stdout);
      const detachedRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(detachedRepair.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(detachedRecord.status, "refused");
      assert.equal(detachedRecord.reason, "branch-safety");
      assert.equal(repo.runGit(["rev-parse", "HEAD"]).stdout.trim(), localTip);
      assert.equal(remoteBranchSha(repo, remote, "main"), remoteTipBefore);
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("executes non-divergent repairs without preview and publishes safely when requested", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-repair-non-divergent-")));
    try {
      const { remote, localTip } = await makeBoundDefaultStream(repo, tmp);

      const upToDate = await repo.runSdRaw(["repair"]);
      assert.equal(upToDate.status, 0, upToDate.stderr || upToDate.stdout);
      const upToDateRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(upToDate.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(upToDateRecord.status, "up-to-date");
      assert.equal(upToDateRecord.pushed, false);

      const upToDatePublish = await repo.runSdRaw(["repair", "-p"]);
      assert.equal(upToDatePublish.status, 0, upToDatePublish.stderr || upToDatePublish.stdout);
      const upToDatePublishRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(upToDatePublish.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(upToDatePublishRecord.status, "up-to-date");
      assert.equal(upToDatePublishRecord.pushed, false);
      assert.equal(remoteBranchSha(repo, remote, "main"), localTip);

      await repo.open("edit", ["conf.txt"], { content: "AHEAD\n" });
      const submitAhead = await repo.runSdRaw(["submit", "-d", "ahead"]);
      assert.equal(submitAhead.status, 0, submitAhead.stderr || submitAhead.stdout);
      const aheadTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const aheadRepair = await repo.runSdRaw(["repair"]);
      assert.equal(aheadRepair.status, 0, aheadRepair.stderr || aheadRepair.stdout);
      const aheadRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(aheadRepair.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(aheadRecord.status, "ahead");
      assert.equal(aheadRecord.pushed, false);
      assert.equal(remoteBranchSha(repo, remote, "main"), localTip);

      const aheadPublish = await repo.runSdRaw(["repair", "-p"]);
      assert.equal(aheadPublish.status, 0, aheadPublish.stderr || aheadPublish.stdout);
      const aheadPublishRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(aheadPublish.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(aheadPublishRecord.status, "ahead");
      assert.equal(aheadPublishRecord.pushed, true);
      assert.equal(remoteBranchSha(repo, remote, "main"), aheadTip);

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
      const fetch = repo.runGit(["fetch", "-q", "origin", "main"]);
      assert.equal(fetch.status, 0, fetch.stderr || fetch.stdout);
      const fastForwardRepair = await repo.runSdRaw(["repair"]);
      assert.equal(fastForwardRepair.status, 0, fastForwardRepair.stderr || fastForwardRepair.stdout);
      const fastForwardRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(fastForwardRepair.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(fastForwardRecord.status, "fast-forward");
      assert.equal(fastForwardRecord.worktreeUpdated, true);
      assert.equal(repo.runGit(["rev-parse", "HEAD"]).stdout.trim(), remoteTip);

      const publishRepair = await repo.runSdRaw(["repair", "-p"]);
      assert.equal(publishRepair.status, 0, publishRepair.stderr || publishRepair.stdout);
      const publishRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(publishRepair.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(publishRecord.status, "up-to-date");
      assert.equal(publishRecord.pushed, false);
      assert.equal(remoteBranchSha(repo, remote, "main"), remoteTip);
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("previews a repair and refuses execution while the worktree is dirty", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-repair-preview-")));
    try {
      const { localTip, remoteTip } = await makeBoundDefaultDivergence(repo, tmp);

      const preview = await repo.runSdRaw(["repair", "-n"]);
      assert.equal(preview.status, 0, preview.stderr || preview.stdout);
      const previewRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(preview.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(previewRecord.status, "preview");
      assert.equal(previewRecord.reason, "default-stream-divergence");
      assert.equal(previewRecord.current, localTip);
      assert.equal(previewRecord.incoming, remoteTip);
      assert.match(String(previewRecord.publishPlan ?? ""), /continue/i);
      assert.deepEqual(asArray(/* SAFETY: asserted as string | string[] | undefined. */ previewRecord.conflictPath as string | string[] | undefined), ["conf.txt"]);

      fs.writeFileSync(path.join(repo.cwd, "scratch.txt"), "dirty\n");
      const dirtyExecute = await repo.runSdRaw(["repair"]);
      assert.equal(dirtyExecute.status, 0, dirtyExecute.stderr || dirtyExecute.stdout);
      assert.equal((/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(dirtyExecute.stdout) as { data: Array<JsonObject> }).data[0]?.status, "refused");
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("records journal details for the repair transaction and keeps it recoverable through continue or abort", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-repair-recover-")));
    try {
      const { localTip, remoteTip } = await makeBoundDefaultDivergence(repo, tmp);

      const execute = await repo.runSdRaw(["repair"]);
      assert.equal(execute.status, 0, execute.stderr || execute.stdout);
      const executeRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(execute.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(executeRecord.status, "conflicted");
      assert.equal(executeRecord.current, localTip);
      assert.equal(executeRecord.incoming, remoteTip);
      assert.equal(executeRecord.published, false);
      assert.equal(executeRecord.worktreeUpdated, true);
      const transactionId = String(executeRecord.transactionId ?? "");
      assert.ok(transactionId.length > 0, "repair should surface a durable transaction id");

      const journal = await repo.runSdRaw(["journal", "-c", "repair", "-m", "1"]);
      assert.equal(journal.status, 0, journal.stderr || journal.stdout);
      const operation = (/* SAFETY: asserted as { data: { operations: Array<{ detail?: JsonObject }> } }. */ JSON.parse(journal.stdout) as { data: { operations: Array<{ detail?: JsonObject }> } }).data.operations[0]!;
      assert.equal(operation.detail?.status, "conflicted");
      assert.equal(operation.detail?.reason, "default-stream-divergence");
      assert.equal(operation.detail?.transactionId, transactionId);
      assert.deepEqual(asArray(/* SAFETY: asserted as string | string[] | undefined. */ operation.detail?.conflictPath as string | string[] | undefined), ["conf.txt"]);

      const resolved = await repo.runSdRaw(["resolve", "conf.txt", "-a", "origin/main"]);
      assert.equal(resolved.status, 0, resolved.stderr || resolved.stdout);

      const cont = await repo.runSdRaw(["continue"]);
      assert.equal(cont.status, 0, cont.stderr || cont.stdout);
      const continued = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(cont.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(continued.status, "merged");
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("preserves conflict state through resolution and consumes the transaction on continue", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-repair-conflicts-")));
    try {
      const { localTip, remoteTip } = await makeBoundDefaultDivergence(repo, tmp);

      const execute = await repo.runSdRaw(["repair"]);
      assert.equal(execute.status, 0, execute.stderr || execute.stdout);
      const conflicts = await repo.runSdRaw(["conflicts"]);
      assert.equal(conflicts.status, 0, conflicts.stderr || conflicts.stdout);
      assert.match(conflicts.stdout, /conf\.txt/);

      const marker = fs.readFileSync(path.join(repo.cwd, "conf.txt"), "utf8");
      assert.match(marker, /<{7}/);
      assert.match(marker, /LOCAL/);
      assert.match(marker, /REMOTE/);

      const resolved = await repo.runSdRaw(["resolve", "conf.txt", "-a", "origin/main"]);
      assert.equal(resolved.status, 0, resolved.stderr || resolved.stdout);

      const cont = await repo.runSdRaw(["continue"]);
      assert.equal(cont.status, 0, cont.stderr || cont.stdout);
      const continued = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(cont.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(continued.status, "merged");

      const newTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const parents = repo.runGit(["rev-list", "--parents", "-n", "1", newTip]).stdout.trim().split(/\s+/).slice(1);
      assert.equal(parents.length, 2, "continue finalizes a two-parent repair commit");
      assert.ok(parents.includes(localTip), "local tip is preserved");
      assert.ok(parents.includes(remoteTip), "remote tip is preserved");
      assert.equal(repo.runGit(["show", `${newTip}:conf.txt`]).stdout, "REMOTE\n");

      const retry = await repo.runSdRaw(["continue"]);
      assert.notEqual(retry.status, 0, "continuing again should consume the repaired transaction");
      assert.match(retry.stderr || retry.stdout, /no conflict transaction/i);
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("aborts a repair before continue and restores the original tip", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-repair-abort-")));
    try {
      await makeBoundDefaultDivergence(repo, tmp);
      const execute = await repo.runSdRaw(["repair"]);
      assert.equal(execute.status, 0, execute.stderr || execute.stdout);
      const headBefore = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const abort = await repo.runSdRaw(["abort"]);
      assert.equal(abort.status, 0, abort.stderr || abort.stdout);
      const headAfter = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(headAfter, headBefore, "abort should not change HEAD");

      const retry = await repo.runSdRaw(["continue"]);
      assert.notEqual(retry.status, 0, "abort should clear the repair transaction");
      assert.match(retry.stderr || retry.stdout, /no conflict transaction/i);
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("publishes the repair when -p is requested", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "orig\n", "seed"]] });
    const tmp = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-repair-publish-")));
    try {
      const { localTip, remoteTip, remote, up } = await makeBoundDefaultDivergence(repo, tmp);
      const execute = await repo.runSdRaw(["repair", "-p"]);
      assert.equal(execute.status, 0, execute.stderr || execute.stdout);
      const executeRecord = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(execute.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(executeRecord.status, "conflicted");
      assert.equal(executeRecord.current, localTip);
      assert.equal(executeRecord.incoming, remoteTip);

      const resolved = await repo.runSdRaw(["resolve", "conf.txt", "-a", "origin/main"]);
      if (resolved.status !== 0) {
        console.error("resolve output", JSON.stringify(resolved));
      }
      assert.equal(resolved.status, 0, resolved.stderr || resolved.stdout);

      const cont = await repo.runSdRaw(["continue"]);
      if (cont.status !== 0) {
        console.error("continue output", JSON.stringify(cont));
      }
      assert.equal(cont.status, 0, cont.stderr || cont.stdout);
      const continued = (/* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(cont.stdout) as { data: Array<JsonObject> }).data[0]!;
      assert.equal(continued.status, "synced");
      assert.equal(continued.pushed, true);

      const newTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(repo.runGit(["show", `${newTip}:conf.txt`]).stdout, "REMOTE\n");
      assert.equal(gitIn(repo, up, ["fetch", "-q", "origin", "main"]).status, 0);
      const published = gitIn(repo, up, ["rev-parse", "FETCH_HEAD"]).stdout.trim();
      assert.equal(published, newTip, `repair publish should update ${remote}`);
    } finally {
      repo.destroy();
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });
});
