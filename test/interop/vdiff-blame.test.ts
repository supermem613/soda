import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { blameRenderedContent } from "../../src/vdiff/blame.js";
import { palMode, TestRepo } from "../e2e/harness.js";

const ALL_ZERO_COMMIT = "0000000000000000000000000000000000000000";

describe("vdiff blame interop", () => {
  it("blames rendered content against a real git repo with synthetic all-zero records", { skip: palMode() === "memory" }, () => {
    const repo = new TestRepo({ seed: [["file.txt", "alpha\nbeta\n", "base"]] });
    try {
      const baseCommit = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const renderedContent = "alpha-changed\nbeta\n";

      const records = blameRenderedContent(renderedContent, {
        cwd: repo.cwd,
        repoRelPath: "file.txt",
      });

      assert.equal(records.length, 2, "rendered content should yield one blame record per line");

      const first = records[0];
      assert.equal(first.commit, ALL_ZERO_COMMIT);
      assert.equal(first.author, "External file (--contents)");
      assert.match(first.summary, /^Version of file\.txt from .+content\.txt$/);
      assert.equal(first.synthetic, true);
      assert.equal(first.allZero, true);
      assert.ok(first.date.length > 0, "synthetic blame record should include a date");

      const second = records[1];
      assert.equal(second.commit, baseCommit);
      assert.equal(second.author, "tester");
      assert.equal(second.summary, "base");
      assert.ok(second.date.length > 0, "real blame record should include an author-time value");
      assert.equal(second.synthetic, false);
      assert.equal(second.allZero, false);
    } finally {
      repo.destroy();
    }
  });
});
