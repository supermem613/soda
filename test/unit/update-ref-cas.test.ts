import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pal } from "../../src/git/pal.js";
import { installRunnerGitBackend, startRefCasWorker, testGitBackend } from "../support/testBackend.js";

function runGit(repo: string, args: string[]): string {
  const result = testGitBackend.run(args, { cwd: repo });
  assert.equal(result.status, 0, result.stderr.toString() || result.stdout.toString());
  return result.stdout.toString().trim();
}

describe("git refs / updateRefCas", () => {
  it("uses git's expected-old ref transaction in production", () => {
    const repo = fs.mkdtempSync(path.join(os.tmpdir(), "soda-update-ref-cas-"));
    try {
      installRunnerGitBackend("production");
      runGit(repo, ["init", "-q", "-b", "main"]);
      runGit(repo, ["config", "user.name", "Soda Test"]);
      runGit(repo, ["config", "user.email", "soda@example.test"]);
      fs.writeFileSync(path.join(repo, "seed.txt"), "one\n");
      runGit(repo, ["add", "seed.txt"]);
      runGit(repo, ["commit", "-qm", "one"]);
      const oldTip = runGit(repo, ["rev-parse", "HEAD"]);

      fs.writeFileSync(path.join(repo, "seed.txt"), "two\n");
      runGit(repo, ["commit", "-qam", "two"]);
      const newTip = runGit(repo, ["rev-parse", "HEAD"]);
      runGit(repo, ["update-ref", "refs/heads/main", oldTip, newTip]);
      testGitBackend.drainCalls();

      pal.refs.updateRefCas("refs/heads/main", newTip, oldTip, repo);

      assert.deepEqual(testGitBackend.drainCalls(), [
        ["update-ref", "refs/heads/main", newTip, oldTip],
      ]);
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  });

  it("allows exactly one of two competing expected-old writers", async () => {
    const repo = fs.mkdtempSync(path.join(os.tmpdir(), "soda-update-ref-race-"));
    try {
      installRunnerGitBackend("production");
      runGit(repo, ["init", "-q", "-b", "main"]);
      runGit(repo, ["config", "user.name", "Soda Test"]);
      runGit(repo, ["config", "user.email", "soda@example.test"]);
      fs.writeFileSync(path.join(repo, "seed.txt"), "base\n");
      runGit(repo, ["add", "seed.txt"]);
      runGit(repo, ["commit", "-qm", "base"]);
      const oldTip = runGit(repo, ["rev-parse", "HEAD"]);

      fs.writeFileSync(path.join(repo, "seed.txt"), "candidate-a\n");
      runGit(repo, ["commit", "-qam", "candidate a"]);
      const candidateA = runGit(repo, ["rev-parse", "HEAD"]);
      runGit(repo, ["reset", "--hard", oldTip]);

      fs.writeFileSync(path.join(repo, "seed.txt"), "candidate-b\n");
      runGit(repo, ["commit", "-qam", "candidate b"]);
      const candidateB = runGit(repo, ["rev-parse", "HEAD"]);
      runGit(repo, ["reset", "--hard", oldTip]);

      const first = await startRefCasWorker(repo, candidateA, oldTip);
      const second = await startRefCasWorker(repo, candidateB, oldTip);
      first.release();
      second.release();
      const results = await Promise.all([first.result, second.result]);

      assert.equal(results.filter((result) => result.ok).length, 1, JSON.stringify(results));
      assert.equal(results.filter((result) => !result.ok).length, 1, JSON.stringify(results));
      assert.match(results.find((result) => !result.ok)?.error ?? "", /update-ref CAS failed/);
      assert.ok([candidateA, candidateB].includes(runGit(repo, ["rev-parse", "refs/heads/main"])));
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  });
});
