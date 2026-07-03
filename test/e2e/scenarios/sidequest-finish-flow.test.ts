import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-finish-")));
}

describe("sd sidequest finish flow", () => {
  it("reports a non-mutating dry-run plan before finishing a sidequest", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const beforeList = JSON.parse((await r.runSd(["sidequest"])).stdout).data[0];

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
      const afterList = JSON.parse((await r.runSd(["sidequest"])).stdout).data[0];
      assert.deepEqual(afterList, beforeList, "dry-run leaves sidequest registry state unchanged");
      assert.ok(fs.existsSync(sqPath), "dry-run leaves the sidequest worktree intact");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("finishes when the sidequest index has a stale no-content-diff entry", { skip: skipAll }, async () => {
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

  it("refuses to finish a stale sidequest before touching the origin", { skip: skipAll }, async () => {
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
      assert.equal(JSON.parse((await r.runSd(["sidequest"])).stdout).data[0].state, "active", "failed finish leaves sidequest active");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refresh brings stale conflicts into the sidequest, and abort restores the sidequest", { skip: skipAll }, async () => {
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
      assert.equal(JSON.parse((await r.runSd(["sidequest"])).stdout).data[0].state, "active", "abort leaves the sidequest active");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("continues a resolved refresh, then finish lands cleanly and prunes the sidequest", { skip: skipAll }, async () => {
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
      assert.equal(JSON.parse((await r.runSd(["sidequest"])).stdout).data.length, 0, "continue deletes the sidequest registry entry");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("records structured trailers on the finished sidequest merge commit", { skip: skipAll }, async () => {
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

  it("discovers a finished sidequest in history from trailer metadata", { skip: skipAll }, async () => {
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

  it("inspects a finished sidequest by merge commit and name", { skip: skipAll }, async () => {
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

  it("routes review commands for an active sidequest", { skip: skipAll }, async () => {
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

  it("routes review commands for a finished sidequest by name and merge commit", { skip: skipAll }, async () => {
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
});
