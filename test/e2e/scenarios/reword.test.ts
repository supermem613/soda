import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface CommitSummary {
  sha: string;
  subject: string;
  message: string;
  tree: string;
  parents: string[];
  authorName: string;
  authorEmail: string;
  authorDate: string;
}

function readCommitSummary(repo: TestRepo, rev: string): CommitSummary {
  const sha = repo.runGit(["rev-parse", rev]).stdout.trim();
  const subject = repo.runGit(["show", "-s", "--format=%s", rev]).stdout.trim();
  const message = repo.runGit(["show", "-s", "--format=%B", rev]).stdout.trim();
  const tree = repo.runGit(["rev-parse", `${rev}^{tree}`]).stdout.trim();
  const parentsLine = repo.runGit(["rev-list", "--parents", "-n", "1", rev]).stdout.trim();
  const parents = parentsLine === "" ? [] : parentsLine.split(/\s+/).slice(1);
  const [authorName, authorEmail, authorDate] = repo.runGit(["show", "-s", "--format=%an%n%ae%n%aI", rev]).stdout.trim().split("\n");

  return { sha, subject, message, tree, parents, authorName, authorEmail, authorDate };
}

describe("sd reword", () => {
  it("rewords pending changelist descriptions before submit", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "updated\n" });

      const reworded = "pending reword subject";
      const reword = await r.runSd(["reword", "-c", "default", "-d", reworded]);
      assert.equal(reword.status, 0, reword.stderr || reword.stdout);

      const submit = await r.runSd(["submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      const subject = readCommitSummary(r, "HEAD").subject;
      assert.equal(subject, reworded);
    } finally {
      r.destroy();
    }
  });

  it("rewords HEAD commits without changing tree, parents, or author metadata", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "first\n" });
      const initialSubmit = await r.runSd(["submit", "-d", "original subject"]);
      assert.equal(initialSubmit.status, 0, initialSubmit.stderr || initialSubmit.stdout);

      const original = readCommitSummary(r, "HEAD");
      assert.equal(original.subject, "original subject");
      assert.equal(original.message, "original subject");

      const reworded = "rewritten subject";
      const reword = await r.runSd(["reword", original.sha, "-d", reworded]);
      assert.equal(reword.status, 0, reword.stderr || reword.stdout);

      const head = readCommitSummary(r, "HEAD");
      assert.notEqual(head.sha, original.sha);
      assert.equal(head.subject, reworded);
      assert.equal(head.message, reworded);
      assert.notEqual(head.message, original.message);
      assert.equal(head.tree, original.tree);
      assert.deepEqual(head.parents, original.parents);
      assert.equal(head.authorName, original.authorName);
      assert.equal(head.authorEmail, original.authorEmail);
      assert.equal(head.authorDate, original.authorDate);
    } finally {
      r.destroy();
    }
  });

  it("rejects rewording an ancestor commit because MVP is HEAD-only", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "first\n" });
      const submit = await r.runSd(["submit", "-d", "initial"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      const ancestor = r.runGit(["rev-list", "--max-parents=0", "HEAD"]).stdout.trim();
      const out = await r.runSd(["reword", ancestor, "-d", "should fail"]);
      assert.notEqual(out.status, 0, `expected ancestor reword to be rejected, got ${out.status}: ${out.stdout}`);
    } finally {
      r.destroy();
    }
  });

  it("rejects rewording a commit already reachable from a remote-tracking ref", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "first\n" });
      const submit = await r.runSd(["submit", "-d", "initial"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      const headSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      r.runGit(["update-ref", "refs/remotes/origin/main", headSha]);

      const out = await r.runSd(["reword", headSha, "-d", "should fail"]);
      assert.notEqual(out.status, 0, `expected remote-tracked reword to be rejected, got ${out.status}: ${out.stdout}`);
    } finally {
      r.destroy();
    }
  });
});
