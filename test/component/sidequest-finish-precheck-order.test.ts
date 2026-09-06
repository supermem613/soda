import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";

import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-precheck-")));
}

type FinishEnvelope = {
  ok: boolean;
  command: string;
  data: Array<{ status: string; cleanup: string; name: string }>;
};

type ErrorEnvelope = {
  ok: boolean;
  command: string;
  error: string;
  hint?: string;
};

// A check that always exits non-zero. Whether it ran is therefore readable from
// the refusal message alone: if the check ran, finish reports the check failure,
// and if a precondition refused first, finish reports that precondition instead.
const FAILING_CHECK = "node -e process.exitCode=1";
const PASSING_CHECK = "node -e process.exitCode=0";

const ORIGIN_DIRTY_ERROR = "soda: the origin worktree has uncommitted changes; finishing sidequest feat would fold over them.";
const CHECK_FAILED_ERROR = "soda: finish check for sidequest feat failed (finish check exited with code 1).";

async function startSidequest(repo: TestRepo, root: string): Promise<{ sqPath: string }> {
  const start = await repo.runSd(["sidequest", "start", "feat", "-r", root]);
  assert.equal(start.status, 0, `sidequest start failed: ${start.stderr || start.stdout}`);
  const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
  return { sqPath };
}

async function submitSidequest(repo: TestRepo, sqPath: string): Promise<void> {
  fs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\n", "utf8");
  const submit = await repo.runSdIn(sqPath, ["submit", "-d", "sidequest work"]);
  assert.equal(submit.status, 0, `sidequest submit failed: ${submit.stderr || submit.stdout}`);
}

async function configureFinishCheck(repo: TestRepo, command: string): Promise<void> {
  assert.equal((await repo.runSd(["config", "set", "sidequest.finishCheck", command])).status, 0, "config set sidequest.finishCheck failed");
}

describe("sd sidequest finish pre-check ordering", () => {
  it("a from-inside finish with a dirty origin is refused before the configured check runs", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const { sqPath } = await startSidequest(repo, root);
      await configureFinishCheck(repo, FAILING_CHECK);
      await submitSidequest(repo, sqPath);

      fs.writeFileSync(path.join(repo.cwd, "conf.txt"), "origin dirty\n", "utf8");

      const finish = await repo.runSdIn(sqPath, ["sidequest", "finish", "feat"]);
      const errorEnvelope = /* SAFETY: asserted as ErrorEnvelope. */ JSON.parse(finish.stdout) as ErrorEnvelope;
      assert.equal(
        errorEnvelope.error,
        ORIGIN_DIRTY_ERROR,
        "the dirty origin is reported, which is the refusal that precedes the configured check",
      );
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("a from-inside finish with a clean origin still runs the configured check", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const { sqPath } = await startSidequest(repo, root);
      await configureFinishCheck(repo, FAILING_CHECK);
      await submitSidequest(repo, sqPath);

      const finish = await repo.runSdIn(sqPath, ["sidequest", "finish", "feat"]);
      const errorEnvelope = /* SAFETY: asserted as ErrorEnvelope. */ JSON.parse(finish.stdout) as ErrorEnvelope;
      assert.equal(
        errorEnvelope.error,
        CHECK_FAILED_ERROR,
        "the configured check still gates a finish whose origin is clean",
      );
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("a dirty origin outside the fold footprint still finishes from the origin worktree", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const { sqPath } = await startSidequest(repo, root);
      await configureFinishCheck(repo, PASSING_CHECK);
      await submitSidequest(repo, sqPath);

      fs.writeFileSync(path.join(repo.cwd, "outside.txt"), "outside dirt\n", "utf8");

      const finish = await repo.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `origin-worktree finish should succeed: ${finish.stderr || finish.stdout}`);
      const successEnvelope = /* SAFETY: asserted as FinishEnvelope. */ JSON.parse(finish.stdout) as FinishEnvelope;
      assert.equal(successEnvelope.ok, true, "origin-worktree finish returns a success envelope");
      assert.equal(successEnvelope.data[0].status, "finished", "origin-worktree finish reports the sidequest folded");
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("a dirty sibling under the same parent directory is outside the fold footprint", async () => {
    const repo = new TestRepo({ seed: [["src/conf.txt", "base\n", "c1"], ["src/other.txt", "keep\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await repo.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `sidequest start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      await configureFinishCheck(repo, PASSING_CHECK);
      fs.writeFileSync(path.join(sqPath, "src", "conf.txt"), "sidequest\n", "utf8");
      const submit = await repo.runSdIn(sqPath, ["submit", "-d", "sidequest work"]);
      assert.equal(submit.status, 0, `sidequest submit failed: ${submit.stderr || submit.stdout}`);

      fs.writeFileSync(path.join(repo.cwd, "src", "other.txt"), "origin sibling dirt\n", "utf8");

      const finish = await repo.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `sibling dirt must not block finish: ${finish.stderr || finish.stdout}`);
      const successEnvelope = /* SAFETY: asserted as FinishEnvelope. */ JSON.parse(finish.stdout) as FinishEnvelope;
      assert.equal(successEnvelope.ok, true, "origin-worktree finish returns a success envelope");
      assert.equal(successEnvelope.data[0].status, "finished", "origin-worktree finish reports the sidequest folded");
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
