import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { fs } from "../../src/platform/hostFs.js";
import { barrierPath } from "../../src/workspace/testBarrier.js";

import { TestRepo } from "./harness.js";

interface SubmitEnvelope {
  ok: boolean;
  command: "submit";
  data?: Array<{ commit?: string; submittedChange?: string; alreadySubmitted?: boolean }>;
}

async function waitForHeadChange(repo: TestRepo, before: string): Promise<string> {
  const deadline = Date.now() + 5_000;
  while (Date.now() < deadline) {
    const head = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
    if (head !== before) {
      return head;
    }
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  throw new Error("submit did not create a commit before the timeout");
}

describe("submit after durable commit", () => {
  it("keeps an already-submitted receipt after a split claim was consumed into HEAD", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a\nb\nc\n", "base"]] });
    try {
      repo.writeFile("a.txt", "a\nB\nc\n");
      const cl = await repo.newCl("consumed");
      assert.equal((await repo.runSd(["chunk", "-c", cl, "a.txt:2-2"])).status, 0);
      const consumedHead = repo.externalCommit("a.txt", "a\nB\nc\n", "external consume");
      const res = await repo.runSd(["submit", "-c", cl]);
      const payload = /* SAFETY: successful submit output uses SubmitEnvelope. */ JSON.parse(res.stdout) as SubmitEnvelope;
      assert.deepEqual({ status: res.status, commit: payload.data?.[0]?.commit, alreadySubmitted: payload.data?.[0]?.alreadySubmitted }, {
        status: 0,
        commit: consumedHead,
        alreadySubmitted: true,
      });
      assert.equal(repo.runGit(["rev-parse", "HEAD"]).stdout.trim(), consumedHead);
    } finally {
      repo.destroy();
    }
  });

  it("reports success when post-commit cleanup fails after the commit is created", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a\n", "base"]] });
    try {
      const open = await repo.open("edit", ["a.txt"], { content: "changed\n" });
      assert.equal(open.status, 0, open.stderr || open.stdout);

      const beforeHead = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const sentinel = barrierPath(repo.workspaceRepoDir(), "submit-barrier");
      fs.writeFileSync(sentinel, "hold submit after commit\n");
      const submit = repo.runSdAsync(["submit", "-d", "durable commit"]);
      const committedHead = await waitForHeadChange(repo, beforeHead);
      repo.writePendingRaw("{ not-json\n");
      fs.rmSync(sentinel, { force: true });

      const res = await submit;
      assert.equal(res.status, 0, res.stderr || res.stdout);
      const payload = /* SAFETY: asserted as SubmitEnvelope. */ JSON.parse(res.stdout) as SubmitEnvelope;
      assert.equal(payload.ok, true);
      assert.equal(payload.command, "submit");
      assert.equal(payload.data?.[0]?.commit, committedHead);
      assert.match(res.stderr, /post-commit cleanup failed/);
    } finally {
      fs.rmSync(barrierPath(repo.workspaceRepoDir(), "submit-barrier"), { force: true });
      repo.destroy();
    }
  });

  it("reports success when the changelist was already consumed into HEAD before submit commits", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a\n", "base"]] });
    try {
      const open = await repo.open("edit", ["a.txt"], { content: "changed\n" });
      assert.equal(open.status, 0, open.stderr || open.stdout);

      repo.runGit(["add", "a.txt"]);
      repo.runGit(["commit", "-qm", "external consume"]);
      const consumedHead = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const res = await repo.runSd(["submit", "-d", "already consumed"]);
      assert.equal(res.status, 0, res.stderr || res.stdout);
      const payload = /* SAFETY: asserted as SubmitEnvelope. */ JSON.parse(res.stdout) as SubmitEnvelope;
      assert.equal(payload.ok, true);
      assert.equal(payload.command, "submit");
      assert.equal(payload.data?.[0]?.commit, consumedHead);
      assert.equal(payload.data?.[0]?.alreadySubmitted, true);
    } finally {
      repo.destroy();
    }
  });
});
