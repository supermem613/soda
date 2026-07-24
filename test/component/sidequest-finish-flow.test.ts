import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs, setHostFs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo, canSymlink } from "./harness.js";

setHostFs(null);

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-finish-")));
}

describe("sd sidequest finish flow", () => {
  it("reports a non-mutating dry-run plan before finishing a sidequest", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const beforeList = JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data[0];

      const dryRun = await r.runSd(["sidequest", "finish", "feat", "--dry-run"]);
      assert.equal(dryRun.status, 0, `dry-run failed: ${dryRun.stderr || dryRun.stdout}`);
      const plan = JSON.parse(dryRun.stdout).data[0];
      assert.equal(plan.status, "planned", "dry-run reports a plan");
      assert.equal(plan.name, "feat");
      assert.equal(plan.stale, false);
      assert.deepEqual(plan.next, ["sd sidequest finish feat"]);
      assert.ok(plan.review, "dry-run includes review metadata");
      assert.equal(plan.review.diffCommand, "sd diff --stream feat", "dry-run review diff command");
      assert.equal(plan.review.vdiffCommand, "sd vdiff --stream feat", "dry-run review vdiff command");
      assert.ok(plan.base, "dry-run includes a sidequest base");
      assert.ok(plan.tip, "dry-run includes a sidequest tip");
      const afterList = JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data[0];
      assert.deepEqual(afterList, beforeList, "dry-run leaves sidequest registry state unchanged");
      assert.ok(fs.existsSync(sqPath), "dry-run leaves the sidequest worktree intact");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("finishes when the sidequest index has a stale no-content-diff entry", async () => {
    const r = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const staleBlob = r.runGitIn(sqPath, ["hash-object", "-w", "--stdin"], { input: "stale-index\n" });
      assert.equal(staleBlob.status, 0, staleBlob.stderr);
      const staged = r.runGitIn(sqPath, ["update-index", "--add", "--cacheinfo", `100644,${staleBlob.stdout.trim()},app.txt`]);
      assert.equal(staged.status, 0, staged.stderr);
      assert.match(r.runGitIn(sqPath, ["status", "--porcelain"]).stdout, /app\.txt/, "test setup creates a stale index entry");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish should ignore stale no-content index entries: ${finish.stderr || finish.stdout}`);
      assert.ok(!fs.existsSync(sqPath), "finish prunes the clean sidequest");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses to finish a stale sidequest before touching the origin", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "origin\n");
      assert.equal((await r.runSd(["submit", "-d", "origin change"])).status, 0, "origin submit failed");

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest change"])).status, 0, "sidequest submit failed");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0, "stale sidequest finish must fail before mutating origin");
      assert.match(finish.stdout, /sidequest feat must be refreshed/i);
      assert.equal(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), "origin\n", "finish does not write conflict markers into origin");
      assert.equal(JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data[0].state, "active", "failed finish leaves sidequest active");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refresh brings stale conflicts into the sidequest, and abort restores the sidequest", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "origin\n");
      assert.equal((await r.runSd(["submit", "-d", "origin change"])).status, 0, "origin submit failed");

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest change"])).status, 0, "sidequest submit failed");

      const refresh = await r.runSd(["sidequest", "refresh", "feat"]);
      assert.equal(refresh.status, 0, `refresh failed: ${refresh.stderr || refresh.stdout}`);
      assert.equal(JSON.parse(refresh.stdout).data[0].status, "conflicted", "refresh stops at conflicts");
      assert.equal(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), "origin\n", "refresh does not write conflict markers into origin");
      assert.match(fs.readFileSync(path.join(sqPath, "conf.txt"), "utf8"), /<{7}|={7}|>{7}/, "conflict markers are in the sidequest");

      const abort = await r.runSdIn(sqPath, ["abort"]);
      assert.equal(abort.status, 0, `abort failed: ${abort.stderr || abort.stdout}`);
      assert.equal(JSON.parse(abort.stdout).data[0].status, "aborted", "abort reports aborted");
      assert.equal(fs.readFileSync(path.join(sqPath, "conf.txt"), "utf8"), "sidequest\n", "abort restores the sidequest worktree");
      assert.equal(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), "origin\n", "abort does not touch origin");
      assert.ok(fs.existsSync(sqPath), "abort leaves the sidequest worktree intact");
      assert.equal(JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data[0].state, "active", "abort leaves the sidequest active");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("continues a resolved refresh, then finish lands cleanly and prunes the sidequest", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "origin\n");
      assert.equal((await r.runSd(["submit", "-d", "origin change"])).status, 0, "origin submit failed");

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest change"])).status, 0, "sidequest submit failed");

      const refresh = await r.runSd(["sidequest", "refresh", "feat"]);
      assert.equal(refresh.status, 0, `refresh failed: ${refresh.stderr || refresh.stdout}`);
      assert.equal(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), "origin\n", "refresh leaves origin unmodified");
      assert.match(fs.readFileSync(path.join(sqPath, "conf.txt"), "utf8"), /<{7}|={7}|>{7}/, "conflict markers are in the sidequest");

      assert.equal((await r.runSdIn(sqPath, ["resolve", "conf.txt", "--current"])).status, 0, "resolve failed");
      const cont = await r.runSdIn(sqPath, ["continue"]);
      assert.equal(cont.status, 0, `continue failed: ${cont.stderr || cont.stdout}`);
      assert.equal(JSON.parse(cont.stdout).data[0].status, "refreshed", "continue finalizes the refresh");
      assert.ok(fs.existsSync(sqPath), "refresh continue leaves the sidequest worktree intact");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish failed: ${finish.stderr || finish.stdout}`);
      const finishResult = JSON.parse(finish.stdout).data[0];
      assert.equal(finishResult.status, "finished", "finish lands the refreshed sidequest");
      assert.ok(finishResult.receipt, "finish output includes a receipt");
      assert.ok(finishResult.receipt.mergeCommit, "finish receipt includes a merge commit");
      assert.ok(Array.isArray(finishResult.receipt.parents), "finish receipt includes parents");
      const mergeCommit = finishResult.receipt.mergeCommit;
      assert.deepEqual(
        finishResult.receipt.reviewCommands,
        [
          `sd diff -c ${mergeCommit}`,
          `sd vdiff -c ${mergeCommit}`,
          `sd sidequest inspect ${mergeCommit}`,
        ],
        "finish receipt includes review commands",
      );
      assert.ok(!fs.existsSync(sqPath), "continue prunes the sidequest worktree");
      assert.equal(JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data.length, 0, "continue deletes the sidequest registry entry");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("classifies a normal successful finish cleanup as pruned", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "work"])).status, 0, "sidequest submit failed");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish failed: ${finish.stderr || finish.stdout}`);
      const fin = JSON.parse(finish.stdout).data[0] as { status: string; cleanup: string };
      assert.equal(fin.status, "finished");
      assert.equal(fin.cleanup, "pruned", "a normal successful finish classifies cleanup as pruned");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("records structured trailers on the finished sidequest merge commit", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish failed: ${finish.stderr || finish.stdout}`);
      const finishResult = JSON.parse(finish.stdout).data[0];
      assert.ok(finishResult.receipt?.mergeCommit, "finish receipt includes a merge commit");
      const mergeCommit = finishResult.receipt.mergeCommit;
      const log = r.runGitIn(r.cwd, ["log", "-1", "--format=%B", mergeCommit]);
      assert.equal(log.status, 0, log.stderr);
      const message = log.stdout;
      assert.match(message, /(^|\n)Sidequest-Name: feat(\n|$)/, "merge commit includes Sidequest-Name trailer");
      assert.match(message, /(^|\n)Sidequest-Base: \S+(\n|$)/, "merge commit includes Sidequest-Base trailer");
      assert.match(message, /(^|\n)Sidequest-Tip: \S+(\n|$)/, "merge commit includes Sidequest-Tip trailer");
      assert.match(message, /(^|\n)Sidequest-Stream: \S+(\n|$)/, "merge commit includes Sidequest-Stream trailer");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("discovers a finished sidequest in history from trailer metadata", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish failed: ${finish.stderr || finish.stdout}`);
      const finishResult = JSON.parse(finish.stdout).data[0];
      const mergeCommit = finishResult.receipt.mergeCommit;
      const history = JSON.parse((await r.runSd(["sidequest", "history"])).stdout).data;
      const entry = history.find((item: { mergeCommit?: string; name?: string }) => item.mergeCommit === mergeCommit);
      assert.ok(entry, `history discovers the finished sidequest using merge commit ${mergeCommit}`);
      assert.equal(entry.name, "feat", "history entry names the finished sidequest");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("inspects a finished sidequest by merge commit and name", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish failed: ${finish.stderr || finish.stdout}`);
      const finishResult = JSON.parse(finish.stdout).data[0];
      const mergeCommit = finishResult.receipt.mergeCommit;
      const inspectByCommit = JSON.parse((await r.runSd(["sidequest", "inspect", mergeCommit])).stdout).data[0];
      assert.equal(inspectByCommit.mergeCommit, mergeCommit, "inspect by merge commit resolves the finished sidequest");
      assert.equal(inspectByCommit.name, "feat", "inspect by merge commit returns the sidequest name");
      assert.ok(inspectByCommit.base, "inspect by merge commit returns a sidequest base");
      assert.ok(inspectByCommit.tip, "inspect by merge commit returns a sidequest tip");
      assert.ok(inspectByCommit.stream, "inspect by merge commit returns a sidequest stream");
      assert.deepEqual(
        inspectByCommit.reviewCommands,
        [
          `sd diff -c ${mergeCommit}`,
          `sd vdiff -c ${mergeCommit}`,
          `sd sidequest inspect ${mergeCommit}`,
        ],
        "inspect by merge commit returns review commands",
      );

      const inspectByName = JSON.parse((await r.runSd(["sidequest", "inspect", "feat"])).stdout).data[0];
      assert.equal(inspectByName.mergeCommit, mergeCommit, "inspect by name resolves the finished sidequest");
      assert.equal(inspectByName.name, "feat", "inspect by name returns the sidequest name");
      assert.ok(inspectByName.base, "inspect by name returns a sidequest base");
      assert.ok(inspectByName.tip, "inspect by name returns a sidequest tip");
      assert.ok(inspectByName.stream, "inspect by name returns a sidequest stream");
      assert.deepEqual(
        inspectByName.reviewCommands,
        [
          `sd diff -c ${mergeCommit}`,
          `sd vdiff -c ${mergeCommit}`,
          `sd sidequest inspect ${mergeCommit}`,
        ],
        "inspect by name returns review commands",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("routes review commands for an active sidequest", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

      const review = JSON.parse((await r.runSd(["sidequest", "review", "feat"])).stdout).data[0];
      assert.equal(review.status, "active", "review reports an active sidequest");
      assert.equal(review.name, "feat", "review returns the sidequest name");
      assert.deepEqual(
        review.reviewCommands,
        ["sd diff --stream feat", "sd vdiff --stream feat"],
        "review returns stream review commands",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("routes review commands for a finished sidequest by name and merge commit", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish failed: ${finish.stderr || finish.stdout}`);
      const finishResult = JSON.parse(finish.stdout).data[0];
      const mergeCommit = finishResult.receipt.mergeCommit;

      const reviewByName = JSON.parse((await r.runSd(["sidequest", "review", "feat"])).stdout).data[0];
      assert.equal(reviewByName.status, "finished", "review by name reports a finished sidequest");
      assert.equal(reviewByName.mergeCommit, mergeCommit, "review by name returns the merge commit");
      assert.equal(reviewByName.name, "feat", "review by name returns the sidequest name");
      assert.deepEqual(
        reviewByName.reviewCommands,
        [
          `sd diff -c ${mergeCommit}`,
          `sd vdiff -c ${mergeCommit}`,
          `sd sidequest inspect ${mergeCommit}`,
        ],
        "review by name returns merge-based review commands",
      );

      const reviewByCommit = JSON.parse((await r.runSd(["sidequest", "review", mergeCommit])).stdout).data[0];
      assert.equal(reviewByCommit.status, "finished", "review by merge commit reports a finished sidequest");
      assert.equal(reviewByCommit.mergeCommit, mergeCommit, "review by merge commit returns the merge commit");
      assert.equal(reviewByCommit.name, "feat", "review by merge commit returns the sidequest name");
      assert.deepEqual(
        reviewByCommit.reviewCommands,
        [
          `sd diff -c ${mergeCommit}`,
          `sd vdiff -c ${mergeCommit}`,
          `sd sidequest inspect ${mergeCommit}`,
        ],
        "review by merge commit returns merge-based review commands",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("blocks finish when the configured finish check fails, leaving the sidequest active", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      assert.equal(
        (await r.runSd(["config", "set", "sidequest.finishCheck", "node -e process.exitCode=1"])).status,
        0,
        "config set sidequest.finishCheck failed",
      );
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const originHeadBefore = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0, "a failing finish check must block finish");
      assert.match(finish.stdout, /finish check for sidequest feat failed/i, "finish reports the failed check");
      const failure = JSON.parse(finish.stdout) as {
        detail?: {
          sidequest?: { name?: string; state?: string };
          finishCheck?: { command?: string; cwd?: string; exitCode?: number };
          next?: string[];
        };
      };
      assert.equal(failure.detail?.sidequest?.name, "feat", "finish-check failure names the sidequest");
      assert.equal(failure.detail?.sidequest?.state, "active", "finish-check failure reports the sidequest remains active");
      assert.equal(failure.detail?.finishCheck?.command, "node -e process.exitCode=1", "finish-check failure reports the command");
      assert.equal(failure.detail?.finishCheck?.cwd, sqPath, "finish-check failure reports the check cwd");
      assert.equal(failure.detail?.finishCheck?.exitCode, 1, "finish-check failure reports the check exit code");
      assert.deepEqual(
        failure.detail?.next,
        ["fix the failing check in the sidequest worktree", "sd sidequest finish feat"],
        "finish-check failure reports the next lifecycle steps",
      );

      const originHeadAfter = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(originHeadAfter, originHeadBefore, "a failing finish check leaves origin unmerged");
      assert.ok(fs.existsSync(sqPath), "a failing finish check leaves the sidequest worktree intact");
      assert.equal(
        JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data[0].state,
        "active",
        "a failing finish check leaves the sidequest active",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("finishes and prunes when the configured finish check passes", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      assert.equal(
        (await r.runSd(["config", "set", "sidequest.finishCheck", "node -e process.exitCode=0"])).status,
        0,
        "config set sidequest.finishCheck failed",
      );
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `passing finish check must allow finish: ${finish.stderr || finish.stdout}`);
      const finishResult = JSON.parse(finish.stdout).data[0];
      assert.equal(finishResult.status, "finished", "passing finish check finishes the sidequest");
      assert.equal(finishResult.parents.length, 2, "passing finish check produces a 2-parent merge");
      assert.ok(!fs.existsSync(sqPath), "passing finish check prunes the sidequest worktree");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("finishes normally when sidequest.finishCheck is unset (off by default)", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `unset finish check finishes as today: ${finish.stderr || finish.stdout}`);
      assert.equal(JSON.parse(finish.stdout).data[0].status, "finished", "unset finish check finishes the sidequest");
      assert.ok(!fs.existsSync(sqPath), "unset finish check prunes the sidequest worktree");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("bypasses a failing finish check with --force and records the bypass on the merge commit", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      assert.equal(
        (await r.runSd(["config", "set", "sidequest.finishCheck", "node -e process.exitCode=1"])).status,
        0,
        "config set sidequest.finishCheck failed",
      );
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const finish = await r.runSd(["sidequest", "finish", "feat", "--force"]);
      assert.equal(finish.status, 0, `--force must bypass the failing check: ${finish.stderr || finish.stdout}`);
      const finishResult = JSON.parse(finish.stdout).data[0];
      assert.equal(finishResult.status, "finished", "--force finishes despite the failing check");
      assert.equal(finishResult.finishCheck.bypassed, true, "--force records the bypass in the finish result");
      const mergeCommit = finishResult.receipt.mergeCommit;
      const log = r.runGitIn(r.cwd, ["log", "-1", "--format=%B", mergeCommit]);
      assert.equal(log.status, 0, log.stderr);
      assert.match(
        log.stdout,
        /(^|\n)Sidequest-Finish-Check: bypassed via --force(\n|$)/,
        "merge commit records the --force bypass",
      );
      assert.ok(!fs.existsSync(sqPath), "--force finish prunes the sidequest worktree");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("reports the finish check plan on dry-run without mutating", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      assert.equal(
        (await r.runSd(["config", "set", "sidequest.finishCheck", "node -e process.exitCode=0"])).status,
        0,
        "config set sidequest.finishCheck failed",
      );
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const originHeadBefore = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();
      const dry = await r.runSd(["sidequest", "finish", "feat", "--dry-run"]);
      assert.equal(dry.status, 0, `dry-run failed: ${dry.stderr || dry.stdout}`);
      const plan = JSON.parse(dry.stdout).data[0];
      assert.equal(plan.status, "planned", "dry-run reports a plan");
      assert.equal(plan.finishCheck.configured, true, "dry-run reports the finish check is configured");
      assert.equal(plan.finishCheck.mode, "explicit", "dry-run reports the explicit finish check mode");
      assert.equal(
        plan.finishCheck.command,
        "node -e process.exitCode=0",
        "dry-run reports the resolved finish check command",
      );

      const originHeadAfter = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(originHeadAfter, originHeadBefore, "dry-run does not mutate origin");
      assert.ok(fs.existsSync(sqPath), "dry-run leaves the sidequest worktree intact");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("finishes cleanly from inside the sidequest worktree, advancing the origin ref by CAS", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "feature.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const originTip = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();
      const streamTip = JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data[0].tip as string;

      const finish = await r.runSdIn(sqPath, ["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish from inside the sidequest failed: ${finish.stderr || finish.stdout}`);
      const fin = JSON.parse(finish.stdout).data[0] as { status: string; commit: string; parents: string[] };
      assert.equal(fin.status, "finished", "finish from inside the sidequest lands the merge");
      assert.deepEqual(fin.parents, [originTip, streamTip], "clean finish records a 2-parent merge of origin and stream tips");

      const mergeCommit = fin.commit;
      assert.ok(mergeCommit, "finish returns the merge commit");
      const originAfter = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(originAfter, mergeCommit, "finish advances the origin ref to the merge commit by CAS from entry.originRef");
      const parents = r.runGitIn(r.cwd, ["log", "-1", "--format=%P", mergeCommit]).stdout.trim().split(/\s+/);
      assert.equal(parents[0], originTip, "the merge commit's first parent is the pre-finish origin tip");
      assert.equal(parents[1], streamTip, "the merge commit's second parent is the sidequest stream tip");

      const message = r.runGitIn(r.cwd, ["log", "-1", "--format=%B", mergeCommit]).stdout;
      assert.match(message, /(^|\n)Sidequest-Name: feat(\n|$)/, "merge commit preserves the Sidequest-Name trailer");
      assert.match(message, /(^|\n)Sidequest-Stream: \S+(\n|$)/, "merge commit preserves the Sidequest-Stream trailer");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("syncs the origin worktree to the fold within finish itself, no follow-up origin command", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "feature.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const finish = await r.runSdIn(sqPath, ["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish from inside failed: ${finish.stderr || finish.stdout}`);
      const mergeCommit = JSON.parse(finish.stdout).data[0].commit as string;

      // Finish MUST leave the origin worktree matching the fold on its own. In
      // the incident the follow-up origin command ran an older sd binary with no
      // reconciler, so a deferred sync never happened; the stale files surfaced
      // as a reverse diff of opened files that a submit would fold back out.
      // Assert with raw git ONLY — no intervening sd command that could mask the
      // miss by reconciling on this build.
      const status = r.runGitIn(r.cwd, ["status", "--porcelain"]).stdout.trim();
      assert.equal(status, "", "finish itself leaves the origin worktree clean against the fold");

      const featurePath = path.join(r.cwd, "feature.txt");
      assert.ok(fs.existsSync(featurePath), "the folded-in file is materialized on disk by finish itself");
      assert.equal(fs.readFileSync(featurePath, "utf8"), "sidequest\n", "the folded content is on disk after finish");
      assert.equal(
        r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim(),
        mergeCommit,
        "the origin worktree HEAD is the fold merge commit",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("leaves the origin worktree clean for a follow-up command after a from-inside finish", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "feature.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const finish = await r.runSdIn(sqPath, ["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish from inside failed: ${finish.stderr || finish.stdout}`);
      const mergeCommit = JSON.parse(finish.stdout).data[0].commit as string;

      // Finish already synced the origin worktree to the fold in its own process.
      // A follow-up origin command must therefore see a clean, fully materialized
      // worktree with no opened files, whatever binary version it runs.
      const opened = await r.runSd(["opened"]);
      assert.equal(opened.status, 0, `opened in the origin worktree failed: ${opened.stderr || opened.stdout}`);

      const featurePath = path.join(r.cwd, "feature.txt");
      assert.ok(fs.existsSync(featurePath), "the folded-in file is present in the origin worktree");
      assert.equal(fs.readFileSync(featurePath, "utf8"), "sidequest\n", "the origin worktree holds the folded sidequest content on disk");
      assert.equal(
        r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim(),
        mergeCommit,
        "the origin worktree HEAD is the fold merge commit",
      );

      const openedData = (JSON.parse(opened.stdout) as {
        data: { changelists?: Array<{ files?: unknown[] }> };
      }).data;
      const openedFileCount = (openedData.changelists ?? []).reduce((n, cl) => n + (cl.files?.length ?? 0), 0);
      assert.equal(openedFileCount, 0, "the synced origin worktree reports no opened files, matching the fold");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("reports an orphaned sidequest husk from inside a finished from-inside sidequest", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "feature.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const finish = await r.runSdIn(sqPath, ["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish from inside failed: ${finish.stderr || finish.stdout}`);
      const finishResult = JSON.parse(finish.stdout).data[0] as { commit: string; status: string };
      assert.equal(finishResult.status, "finished", "from-inside finish lands the sidequest");
      const mergeCommit = finishResult.commit;

      const status = await r.runSdIn(sqPath, ["status"]);
      assert.equal(status.status, 0, `status from inside the finished sidequest failed: ${status.stderr || status.stdout}`);
      const statusPayload = JSON.parse(status.stdout);
      const summary = statusPayload.data?.summary ?? statusPayload.data;
      assert.ok(summary, "status output includes a summary object");
      assert.equal(summary?.sidequestState, "orphaned", "status summary reports the terminal orphaned sidequest state");
      assert.equal(summary?.sidequestName, "feat", "status summary includes the sidequest name");
      assert.equal(summary?.mergeCommit, mergeCommit, "status summary includes the merge commit");
      assert.equal(summary?.mainRepo?.root, r.cwd, "status summary preserves the origin repo root for an orphaned husk");
      assert.equal(summary?.mainRepo?.name, path.basename(r.cwd), "status summary names the origin repo for an orphaned husk");
      assert.match(summary?.reclaimHint ?? "", /leave the sidequest directory before running 'sd sidequest reclaim'/i, "status summary tells the user to leave the sidequest directory before reclaiming it");
      assert.match(summary?.reclaimHint ?? "", /sd doctor --fix|start(?:ing)? a new sidequest/i, "status summary includes a reclaim hint");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("finish is NOT blocked by an unrelated dirty origin file (unstaged)", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"], ["b.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "b.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const dirtyBytes = Buffer.from([0x00, 0x01, 0x02, 0x03, 0x0a]);
      fs.writeFileSync(path.join(r.cwd, "a.txt"), dirtyBytes);

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `from-origin finish should ignore an unrelated dirty origin file: ${finish.stderr || finish.stdout}`);
      assert.ok(!fs.existsSync(sqPath), "finish prunes the sidequest");
      assert.deepEqual(fs.readFileSync(path.join(r.cwd, "a.txt")), dirtyBytes, "finish preserves the unrelated dirty bytes");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("finish is NOT blocked by unrelated dirty origin files that are staged or untracked", async () => {
    const dirtyBytes = Buffer.from([0x00, 0x01, 0x02, 0x03, 0x0a]);
    const cases = [
      {
        name: "staged",
        prepare: (repo: TestRepo, dirtyPath: string): void => {
          fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
          repo.runGit(["add", dirtyPath]);
        },
        dirtyPath: "a.txt",
      },
      {
        name: "untracked",
        prepare: (repo: TestRepo, dirtyPath: string): void => {
          fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
        },
        dirtyPath: "c.txt",
      },
    ] as const;

    for (const scenario of cases) {
      const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"], ["b.txt", "base\n", "c1"]] });
      const root = mkRoot();
      try {
        const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
        assert.equal(start.status, 0, `start failed for ${scenario.name}: ${start.stderr || start.stdout}`);
        const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

        fs.writeFileSync(path.join(sqPath, "b.txt"), "sidequest\n");
        assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, `sidequest submit failed for ${scenario.name}`);

        scenario.prepare(r, scenario.dirtyPath);

        const finish = await r.runSd(["sidequest", "finish", "feat"]);
        assert.equal(finish.status, 0, `${scenario.name} finish should ignore an unrelated dirty origin file: ${finish.stderr || finish.stdout}`);
        assert.ok(!fs.existsSync(sqPath), `${scenario.name} finish prunes the sidequest`);
        assert.deepEqual(fs.readFileSync(path.join(r.cwd, scenario.dirtyPath)), dirtyBytes, `${scenario.name} finish preserves the unrelated dirty bytes`);
      } finally {
        r.destroy();
        fs.rmSync(root, { recursive: true, force: true });
      }
    }
  });

  it("finish still blocks on OVERLAPPING dirty origin file", async () => {
    const dirtyBytes = Buffer.from([0x00, 0x01, 0x02, 0x03, 0x0a]);
    const cases = [
      {
        name: "same-path unstaged",
        sidequestPath: "b.txt",
        dirtyPath: "b.txt",
        prepare: (repo: TestRepo, dirtyPath: string): void => {
          fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
        },
      },
      {
        name: "same-path staged",
        sidequestPath: "b.txt",
        dirtyPath: "b.txt",
        prepare: (repo: TestRepo, dirtyPath: string): void => {
          fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
          repo.runGit(["add", dirtyPath]);
        },
      },
      {
        name: "directory-prefix ancestor/descendant collision",
        sidequestPath: "nested/file.txt",
        dirtyPath: "nested/child.txt",
        prepare: (repo: TestRepo, dirtyPath: string): void => {
          fs.mkdirSync(path.dirname(path.join(repo.cwd, dirtyPath)), { recursive: true });
          fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
        },
      },
      {
        name: "canonical case/NFC alias",
        sidequestPath: "b.txt",
        dirtyPath: "B.txt",
        prepare: (repo: TestRepo, dirtyPath: string): void => {
          fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
        },
      },
      {
        name: "untracked symlink/junction ancestor",
        sidequestPath: "link/file.txt",
        dirtyPath: "link/child.txt",
        prepare: (repo: TestRepo, dirtyPath: string): void => {
          if (!canSymlink(repo)) {
            fs.mkdirSync(path.dirname(path.join(repo.cwd, dirtyPath)), { recursive: true });
            fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
            return;
          }
          const targetDir = path.join(repo.cwd, "link-target");
          fs.mkdirSync(targetDir, { recursive: true });
          const linkPath = path.join(repo.cwd, "link");
          fs.symlinkSync(targetDir, linkPath, process.platform === "win32" ? "junction" : "dir");
          fs.writeFileSync(path.join(repo.cwd, dirtyPath), dirtyBytes);
        },
      },
    ] as const;

    for (const scenario of cases) {
      const r = new TestRepo({ seed: [["a.txt", "base\n", "c1"], ["b.txt", "base\n", "c1"]] });
      const root = mkRoot();
      try {
        const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
        assert.equal(start.status, 0, `start failed for ${scenario.name}: ${start.stderr || start.stdout}`);
        const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

        const sidequestDest = path.join(sqPath, scenario.sidequestPath);
        fs.mkdirSync(path.dirname(sidequestDest), { recursive: true });
        fs.writeFileSync(sidequestDest, "sidequest\n");
        assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, `sidequest submit failed for ${scenario.name}`);

        scenario.prepare(r, scenario.dirtyPath);

        const originTip = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();
        const finish = await r.runSd(["sidequest", "finish", "feat"]);
        assert.notEqual(finish.status, 0, `${scenario.name} finish should block on overlapping dirty origin content`);
        assert.match(finish.stdout, /origin worktree has uncommitted changes/i, `${scenario.name} finish reports the dirty origin worktree`);

        assert.equal(r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim(), originTip, `${scenario.name} finish leaves the origin ref unmoved`);
        assert.equal(JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data[0].state, "active", `${scenario.name} finish leaves the sidequest active`);
        if (scenario.name !== "untracked symlink/junction ancestor") {
          assert.equal(fs.readFileSync(path.join(r.cwd, scenario.dirtyPath), "utf8"), dirtyBytes.toString("utf8"), `${scenario.name} finish preserves the dirty bytes`);
        } else {
          assert.equal(fs.existsSync(path.join(r.cwd, "link")), true, `${scenario.name} preserve the symlink ancestor on disk`);
        }
      } finally {
        r.destroy();
        fs.rmSync(root, { recursive: true, force: true });
      }
    }
  });

  it("refuses a from-inside finish when the origin worktree has uncommitted changes, preserving them", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "feature.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      // A genuine uncommitted edit sits in the origin worktree when the finish
      // runs. Because finish now syncs the origin worktree to the fold itself, it
      // must refuse up front rather than reset --hard over the edit. It must not
      // advance the origin ref and must leave the edit on disk and the sidequest
      // active, exactly like a from-origin finish against a dirty worktree.
      fs.writeFileSync(path.join(r.cwd, "conf.txt"), "genuine origin edit\n");
      const originTip = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();

      const finish = await r.runSdIn(sqPath, ["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0, "from-inside finish refuses while the origin worktree is dirty");
      assert.match(finish.stdout, /uncommitted/i, "the refusal names the uncommitted origin changes");

      assert.equal(fs.readFileSync(path.join(r.cwd, "conf.txt"), "utf8"), "genuine origin edit\n", "the genuine edit is preserved on disk");
      assert.equal(
        r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim(),
        originTip,
        "a refused from-inside finish leaves the origin ref unmoved",
      );
      assert.equal(
        JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data[0].state,
        "active",
        "a refused from-inside finish leaves the sidequest active",
      );
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses to finish when the origin worktree has uncommitted changes", async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "feature.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      // The dirtied path must collide with the fold footprint so the narrowed
      // from-origin guard still refuses. feature.txt is the path the fold writes,
      // so an untracked origin feature.txt is a genuine overlap the fold would clobber.
      fs.writeFileSync(path.join(r.cwd, "feature.txt"), "origin-dirty\n");

      const originTip = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();
      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0, "finish must refuse while an overlapping origin path is dirty");
      assert.match(finish.stdout, /uncommitted|dirty/i, "finish reports the dirty origin worktree");

      const originAfter = r.runGitIn(r.cwd, ["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(originAfter, originTip, "a refused finish leaves the origin ref unmoved");
      assert.equal(JSON.parse((await r.runSd(["sidequest", "list"])).stdout).data[0].state, "active", "a refused finish leaves the sidequest active");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
