import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";
import { readHeadDirect } from "../../src/git/head.js";
import { readRecords } from "../../src/journal/log.js";
import { submitAtomicDir } from "../../src/workspace/paths.js";
import { barrierPath, barrierReachedPath } from "../../src/workspace/testBarrier.js";
import {
  TestRepo,
  supportsSubprocessInterop,
  type DisabledChildProcess,
} from "../support/testRepo.js";

// This is the existing MAX_WAIT_MS bound from src/workspace/testBarrier.ts.
const BARRIER_MAX_WAIT_MS = 30_000;

async function waitForDurableSubmit(
  repo: TestRepo,
  child: DisabledChildProcess,
  reached: string,
  previousHead: string,
): Promise<string> {
  const deadline = Date.now() + BARRIER_MAX_WAIT_MS;
  while (Date.now() < deadline) {
    if (fs.existsSync(reached)) {
      const head = readHeadDirect(repo.cwd).sha;
      if (head !== null && head !== previousHead) {
        return head;
      }
    }
    if (child.exitCode !== null || child.signalCode !== null) {
      throw new Error("submit child exited before reaching a durable commit at the barrier");
    }
    await new Promise<void>((resolve) => setImmediate(resolve));
  }
  throw new Error(`submit barrier was not reached with a durable HEAD change within ${BARRIER_MAX_WAIT_MS}ms`);
}

test(
  "submit recovery after killing the actual child is idempotent",
  async () => {
    if (!supportsSubprocessInterop()) {
      return;
    }
    const repo = new TestRepo({
      seed: [["tracked.txt", "before crash\n", "seed"]],
    });
    let submitChild: DisabledChildProcess | undefined;
    let recoveryChild: DisabledChildProcess | undefined;
    let independentChild: DisabledChildProcess | undefined;
    const workspaceDir = () => repo.workspaceRepoDir();
    const barrier = () => barrierPath(repo.workspaceWorktreeDir(), "submit-barrier");
    const reached = () => barrierReachedPath(repo.workspaceWorktreeDir(), "submit-barrier");

    try {
      await repo.open("edit", ["tracked.txt"], { content: "after crash\n" });
      const beforeHead = readHeadDirect(repo.cwd).sha;
      assert.ok(beforeHead !== null);
      const barrierFile = barrier();
      const reachedFile = reached();
      fs.writeFileSync(barrierFile, "");

      submitChild = repo.spawnSdRaw(["submit", "-d", "crash recovery"]);
      assert.ok(submitChild.pid > 0);
      assert.equal(submitChild.exitCode, null);
      const durableHead = await waitForDurableSubmit(repo, submitChild, reachedFile, beforeHead);
      assert.notEqual(durableHead, beforeHead);
      assert.equal(submitChild.kill("SIGTERM"), true);
      const killed = await submitChild.closed;
      assert.notEqual(killed.status, 0, killed.stderr || killed.stdout);
      assert.ok(submitChild.exitCode !== null || submitChild.signalCode !== null);

      fs.rmSync(barrierFile, { force: true });
      fs.rmSync(reachedFile, { force: true });

      recoveryChild = repo.spawnSdRaw(["submit", "-d", "crash recovery"]);
      assert.ok(recoveryChild.pid > 0);
      const recovery = await recoveryChild.closed;
      assert.equal(recovery.status, 0, recovery.stderr || recovery.stdout);

      const recoveredHead = readHeadDirect(repo.cwd).sha;
      assert.equal(recoveredHead, durableHead);
      assert.equal(
        repo.runGit(["rev-list", "--count", `${beforeHead}..${recoveredHead}`]).stdout.trim(),
        "1",
      );
      assert.deepEqual(repo.readBytes("tracked.txt"), Buffer.from("after crash\n"));

      const pending = repo.readPending();
      assert.equal(pending.changelists.default, undefined);
      assert.equal(
        Object.values(pending.changelists).reduce((count, changelist) => count + changelist.files.length, 0),
        0,
      );
      assert.deepEqual(pending.chunkOwnership ?? {}, {});

      const submitRecords = readRecords(repo.journalSinkDir(), 100);
      const submitBegins = submitRecords.filter((record) => record.type === "begin" && record.command === "submit");
      const submitEnds = submitRecords.filter((record) => record.type === "end" && record.recovery !== undefined);
      assert.equal(submitBegins.length, 2);
      assert.equal(new Set(submitBegins.map((record) => record.eventId)).size, 2);
      assert.equal(submitEnds.length, 1);

      const submitAtomic = submitAtomicDir(workspaceDir(), repo.workspaceWorktreeDir().split(/[\\/]/).at(-1)!);
      assert.equal(fs.existsSync(submitAtomic), false);
      assert.equal(fs.existsSync(barrierFile), false);
      assert.equal(fs.existsSync(reachedFile), false);

      await repo.open("edit", ["tracked.txt"], { content: "independent change\n" });
      independentChild = repo.spawnSdRaw(["submit", "-d", "independent change"]);
      assert.ok(independentChild.pid > 0);
      const independent = await independentChild.closed;
      assert.equal(independent.status, 0, independent.stderr || independent.stdout);
      const independentHead = readHeadDirect(repo.cwd).sha;
      assert.notEqual(independentHead, recoveredHead);
      assert.equal(
        repo.runGit(["rev-list", "--count", `${recoveredHead}..${independentHead}`]).stdout.trim(),
        "1",
      );
      assert.deepEqual(repo.readBytes("tracked.txt"), Buffer.from("independent change\n"));
    } finally {
      const barrierFile = barrier();
      const reachedFile = reached();
      fs.rmSync(barrierFile, { force: true });
      fs.rmSync(reachedFile, { force: true });
      if (submitChild !== undefined && submitChild.exitCode === null && submitChild.signalCode === null) {
        await submitChild.closed;
      }
      if (recoveryChild !== undefined && recoveryChild.exitCode === null && recoveryChild.signalCode === null) {
        await recoveryChild.closed;
      }
      if (independentChild !== undefined && independentChild.exitCode === null && independentChild.signalCode === null) {
        await independentChild.closed;
      }
      repo.destroy();
    }
  },
);
