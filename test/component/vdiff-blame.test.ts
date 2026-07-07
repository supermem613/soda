import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { blameRenderedContent } from "../../src/vdiff/blame.js";
import { TestRepo } from "./harness.js";

const ALL_ZERO_COMMIT = "0000000000000000000000000000000000000000";

describe("vdiff blame", () => {
  it("uses synthetic blame records for rendered content that diverges from the tracked file", () => {
    const repo = new TestRepo();
    try {
      repo.setGitConfig("user.name", "tester");
      repo.setGitConfig("user.email", "tester@example.com");
      repo.writeFile("file.txt", "alpha\nbeta\n");
      repo.runGit(["add", "file.txt"]);
      repo.runGit(["commit", "-qm", "base"]);
      const baseCommit = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const calls: Array<{ content: string; repoRelPath: string }> = [];
      const records = blameRenderedContent("alpha-changed\nbeta\n", {
        cwd: repo.cwd,
        repoRelPath: "file.txt",
        runner: (call) => {
          calls.push({ content: call.content, repoRelPath: call.repoRelPath });
          const porcelain = [
            `${ALL_ZERO_COMMIT} 1 1`,
            "author External file (--contents)",
            "author-mail <external@example.com>",
            "author-time 1234567890",
            "summary Version of file.txt from content.txt",
            `${baseCommit} 2 2`,
            "author tester",
            "author-mail <tester@example.com>",
            "author-time 1234567890",
            "summary base",
          ].join("\n");
          return { status: 0, stdout: porcelain, stderr: "" };
        },
      });

      assert.deepEqual(calls, [{ content: "alpha-changed\nbeta\n", repoRelPath: "file.txt" }]);
      assert.equal(records.length, 2, "rendered content should yield one blame record per line");

      const [first, second] = records;
      assert.equal(first.commit, ALL_ZERO_COMMIT);
      assert.equal(first.author, "External file (--contents)");
      assert.equal(first.summary, "Version of file.txt from content.txt");
      assert.equal(first.synthetic, true);
      assert.equal(first.allZero, true);
      assert.equal(first.date, "1234567890");

      assert.equal(second.commit, baseCommit);
      assert.equal(second.author, "tester");
      assert.equal(second.summary, "base");
      assert.equal(second.date, "1234567890");
      assert.equal(second.synthetic, false);
      assert.equal(second.allZero, false);
    } finally {
      repo.destroy();
    }
  });
});
