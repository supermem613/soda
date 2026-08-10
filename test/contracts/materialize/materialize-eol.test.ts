// AUDIT KEEP_REAL_GIT: worktree form after revert must match real autocrlf checkout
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
});
