import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { pal } from "../../src/git/pal.js";
import {
  commitRootWorktreeFileOntoHeadViaFs,
  materializePlainSeed,
} from "../contracts/git/plain-seed.js";
import { installRunnerGitBackend, startRefCasWorker, testGitBackend } from "../support/testBackend.js";

function writeMainRef(repo: string, sha: string): void {
  fs.writeFileSync(path.join(repo, ".git", "refs", "heads", "main"), `${sha}\n`);
}

function readMainRef(repo: string): string {
  return fs.readFileSync(path.join(repo, ".git", "refs", "heads", "main"), "utf8").trim();
}

describe("git refs / updateRefCas", () => {
  it("uses git's expected-old ref transaction in production", () => {
    const repo = fs.mkdtempSync(path.join(os.tmpdir(), "soda-update-ref-cas-"));
    try {
      materializePlainSeed(repo);
      installRunnerGitBackend("production");

      fs.writeFileSync(path.join(repo, "hello.txt"), "two\n");
      const { parent: oldTip, tip: newTip } = commitRootWorktreeFileOntoHeadViaFs(repo, "hello.txt", "two");
      writeMainRef(repo, oldTip);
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
      materializePlainSeed(repo);
      installRunnerGitBackend("production");

      fs.writeFileSync(path.join(repo, "hello.txt"), "candidate-a\n");
      const { parent: oldTip, tip: candidateA } = commitRootWorktreeFileOntoHeadViaFs(
        repo,
        "hello.txt",
        "candidate a",
      );
      writeMainRef(repo, oldTip);

      fs.writeFileSync(path.join(repo, "hello.txt"), "candidate-b\n");
      const { tip: candidateB } = commitRootWorktreeFileOntoHeadViaFs(repo, "hello.txt", "candidate b");
      writeMainRef(repo, oldTip);

      const first = await startRefCasWorker(repo, candidateA, oldTip);
      const second = await startRefCasWorker(repo, candidateB, oldTip);
      first.release();
      second.release();
      const results = await Promise.all([first.result, second.result]);

      assert.equal(results.filter((result) => result.ok).length, 1, JSON.stringify(results));
      assert.equal(results.filter((result) => !result.ok).length, 1, JSON.stringify(results));
      assert.match(results.find((result) => !result.ok)?.error ?? "", /update-ref CAS failed/);
      assert.ok([candidateA, candidateB].includes(readMainRef(repo)));
    } finally {
      fs.rmSync(repo, { recursive: true, force: true });
    }
  });
});
