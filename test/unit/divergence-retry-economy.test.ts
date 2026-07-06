import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { reconcileBranch } from "../../src/git/divergence.js";
import { testGitBackend } from "../support/testBackend.js";

function tmpDir(prefix: string): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
}

function countCalls(calls: string[][], pred: (args: string[]) => boolean): number {
  return calls.filter(pred).length;
}

describe("reconcileBranch (retry-loop spawn economy)", () => {
  it("reads the local tip and its tree exactly once across a multi-attempt push storm", async () => {
    const rejectPushes = 2;
    const root = tmpDir("sd-reconcile-econ-");
    const remote = path.join(root, "remote.git");
    const repo = path.join(root, "repo");
    const peer = path.join(root, "peer");
    try {
      testGitBackend.run(["init", "--bare"], { cwd: remote });
      testGitBackend.run(["init"], { cwd: repo });
      fs.writeFileSync(path.join(repo, "f"), "base\n", "utf8");
      testGitBackend.run(["add", "f"], { cwd: repo });
      testGitBackend.run(["commit", "-qm", "base"], { cwd: repo });
      testGitBackend.run(["remote", "add", "origin", remote], { cwd: repo });
      testGitBackend.run(["push", "origin", "main"], { cwd: repo });
      testGitBackend.clone(remote, peer, { cwd: root });
      fs.writeFileSync(path.join(peer, "f"), "base\n", "utf8");
      fs.writeFileSync(path.join(peer, "g"), "theirs\n", "utf8");
      testGitBackend.run(["add", "f"], { cwd: peer });
      testGitBackend.run(["add", "g"], { cwd: peer });
      testGitBackend.run(["commit", "-qm", "theirs"], { cwd: peer });
      testGitBackend.run(["push", "origin", "main"], { cwd: peer });
      fs.writeFileSync(path.join(repo, "f"), "ours\n", "utf8");
      testGitBackend.run(["add", "f"], { cwd: repo });
      testGitBackend.run(["commit", "-qm", "ours"], { cwd: repo });
      const ours = testGitBackend.run(["rev-parse", "refs/heads/main"], { cwd: repo }).stdout.toString("utf8").trim();

      testGitBackend.rejectNextPushes(remote, "main", rejectPushes);
      testGitBackend.drainCalls();
      const outcome = await reconcileBranch({
        repoRoot: repo,
        branch: "main",
        remote: "origin",
        publish: true,
        scratchIndex: path.join(root, `sd-reconcile-econ-${process.pid}.idx`),
      });
      const calls = testGitBackend.drainCalls();

      // The storm ran the full loop rejectPushes + 1 times.
      assert.equal(outcome.attempts, rejectPushes + 1);
      assert.equal(outcome.status, "reconciled");

      // The local tip and its tree never change while the loop spins, so each
      // must be read exactly once no matter how many retries the push storm
      // forced.
      const tipReads = countCalls(calls, (a) => a[0] === "rev-parse" && a[1] === "refs/heads/main");
      const oursTreeReads = countCalls(calls, (a) => a[0] === "ls-tree" && a[a.length - 1] === ours);
      assert.equal(tipReads, 1, "local tip (rev-parse refs/heads/main) should be read once");
      assert.equal(oursTreeReads, 1, "ours tree (ls-tree of the local tip) should be read once");
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
