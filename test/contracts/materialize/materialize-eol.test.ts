import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

// These tests run only under the production PAL (real git). They live under
// test/contracts/ so run.mjs routes them to the real backend even in the
// default `npm test` mode; the memory PAL pins autocrlf off and cannot
// exercise git's EOL/clean-smudge filters.

describe("worktree materialization matches a native git checkout under autocrlf", () => {
  it("sd revert restores the committed content in the worktree's filter form", async () => {
    const r = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      // With autocrlf=true and no eol gitattribute, the committed blob is
      // LF-normalized while the correct working-tree form is CRLF. A native
      // checkout writes CRLF; a raw blob write leaves LF and git then reports
      // the path as modified.
      r.commit("f.txt", "line1\r\nline2\r\nline3\r\n", "seed");
      r.writeFile("f.txt", "line1 changed\r\nline2\r\nline3\r\n");

      const rv = await r.runSd(["revert", "f.txt"]);
      assert.equal(rv.status, 0, rv.stderr || rv.stdout);

      assert.equal(
        r.porcelain("f.txt"),
        "",
        "revert must leave a filter-clean worktree matching a native checkout",
      );
    } finally {
      r.destroy();
    }
  });

  it("sd merge --abort restores merge-touched paths in the worktree's filter form", async () => {
    const r = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      // Base commit on the default stream. autocrlf=true stores an LF blob; the
      // native checkout form is CRLF.
      r.commit("conf.txt", "orig\r\nkeep\r\n", "seed");

      // feature-a changes conf.txt and submits, moving that stream's tip.
      assert.equal((await r.runSd(["stream", "feature-a"])).status, 0);
      r.writeFile("conf.txt", "AAA\r\nkeep\r\n");
      assert.equal((await r.runSd(["assign", "-c", "default", "conf.txt"])).status, 0);
      const submitA = await r.runSd(["submit", "-d", "a edit"]);
      assert.equal(submitA.status, 0, submitA.stderr || submitA.stdout);

      // Move to a second stream forked from the base; it does not touch conf.txt.
      assert.equal((await r.runSd(["stream", "default"])).status, 0);
      assert.equal((await r.runSd(["stream", "feature-b"])).status, 0);

      // Merge feature-a into feature-b, then abort. Abort restores every
      // merge-touched path (conf.txt) to feature-b's tip via the committed blob.
      const merge = await r.runSd(["merge", "feature-a"]);
      assert.equal(merge.status, 0, merge.stderr || merge.stdout);
      const abort = await r.runSd(["merge", "--abort"]);
      assert.equal(abort.status, 0, abort.stderr || abort.stdout);

      assert.equal(
        r.porcelain("conf.txt"),
        "",
        "merge --abort must restore paths in the worktree's filter form, not raw blob bytes",
      );
    } finally {
      r.destroy();
    }
  });
});
