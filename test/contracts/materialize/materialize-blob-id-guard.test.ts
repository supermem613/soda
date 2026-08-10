import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { worktreeForm } from "../../../src/git/materialize.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

// worktreeForm accepts a blobSha parameter that is documented as an existing committed blob. Git happily resolves a rev such as head to a commit object, so an unguarded call can write commit object text into a tracked file. This guard matters because the helper must reject non-blob revisions before they reach the object plumbing.

describe("worktreeForm guards blobSha against non-blob revisions", () => {
  it("rejects a have-revision that is not a blob id", () => {
    const r = new RealSdRepo();
    try {
      r.commit("a.txt", "real content\n", "init");
      assert.throws(() => worktreeForm(r.cwd, "a.txt", { blobSha: "head" }), /blob/i, "worktreeForm must reject the non-blob have-revision \"head\" instead of returning commit-object bytes");
    } finally {
      r.destroy();
    }
  });


  it("rejects a have-revision that names a commit object id", () => {
    const r = new RealSdRepo();
    try {
      r.commit("a.txt", "real content\n", "init");
      const commitSha = r.git(["rev-parse", "HEAD"]).stdout.trim();
      assert.match(commitSha, /^[0-9a-f]{40}$/);
      assert.equal(r.git(["cat-file", "-t", commitSha]).stdout.trim(), "commit");
      assert.throws(
        () => worktreeForm(r.cwd, "a.txt", { blobSha: commitSha }),
        /blob/i,
        "worktreeForm must reject a commit object id instead of returning commit-object bytes",
      );
    } finally {
      r.destroy();
    }
  });

    it("still materializes a real blob id", () => {
    const r = new RealSdRepo();
    try {
      r.git(["config", "core.autocrlf", "false"]);
      r.commit("a.txt", "real content\n", "init");
      const sha = r.git(["rev-parse", "HEAD:a.txt"]).stdout.trim();
      assert.match(sha, /^[0-9a-f]{40}$/, `setup: rev-parse must yield a blob sha, got: ${sha}`);
      const got = worktreeForm(r.cwd, "a.txt", { blobSha: sha }).toString("utf8");
      assert.equal(got, "real content\n", "a real blob id must still materialize its content");
    } finally {
      r.destroy();
    }
  });
});
