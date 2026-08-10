// MemoryPal: worktreeForm rejects non-blob have-revisions before materialize.
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { worktreeForm } from "../../src/git/materialize.js";
import { TestRepo } from "./harness.js";

describe("worktreeForm guards blobSha against non-blob revisions under MemoryPal", () => {
  it("rejects a have-revision that is not a blob id", () => {
    const r = new TestRepo({ seed: [["a.txt", "real content\n", "init"]] });
    try {
      assert.throws(
        () => worktreeForm(r.cwd, "a.txt", { blobSha: "head" }),
        /blob/i,
        'worktreeForm must reject the non-blob have-revision "head"',
      );
    } finally {
      r.destroy();
    }
  });

  it("rejects a have-revision that names a commit object id", () => {
    const r = new TestRepo({ seed: [["a.txt", "real content\n", "init"]] });
    try {
      const commitSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.match(commitSha, /^[0-9a-f]{40}$/);
      assert.equal(r.runGit(["cat-file", "-t", commitSha]).stdout.trim(), "commit");
      assert.throws(
        () => worktreeForm(r.cwd, "a.txt", { blobSha: commitSha }),
        /blob/i,
        "worktreeForm must reject a commit object id",
      );
    } finally {
      r.destroy();
    }
  });

  it("still materializes a real blob id", () => {
    const r = new TestRepo({ seed: [["a.txt", "real content\n", "init"]] });
    try {
      const sha = r.runGit(["rev-parse", "HEAD:a.txt"]).stdout.trim();
      assert.match(sha, /^[0-9a-f]{40}$/);
      const got = worktreeForm(r.cwd, "a.txt", { blobSha: sha }).toString("utf8");
      assert.equal(got, "real content\n");
    } finally {
      r.destroy();
    }
  });
});
