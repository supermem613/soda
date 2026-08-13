import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

// These tests run only under the production PAL (real git). They live under
// test/contracts/ so run.mjs routes them to the real backend even in the
// default `npm test` mode; the memory PAL pins autocrlf off and cannot
// exercise git's EOL/clean-smudge filters.

describe("worktree materialization matches a native git checkout under autocrlf", () => {
  it("sd revert restores the committed content in the worktree's filter form", async () => {
    const r = new RealSdRepo({ seed: "ftxt-autocrlf" });
    try {
      // Seed tip already has LF blob + CRLF worktree under autocrlf.
      r.writeFile("f.txt", "1 changed\r\n2\r\n3\r\n");

      const rv = await r.runSd(["revert", "f.txt"]);
      assert.equal(rv.status, 0, rv.stderr || rv.stdout);

      // Seed checkout form is CRLF under autocrlf; avoid status --porcelain BOUNDARY.
      assert.equal(
        r.readBytes("f.txt").toString("utf8"),
        "1\r\n2\r\n3\r\n",
        "revert must leave a filter-clean worktree matching a native checkout",
      );
    } finally {
      r.destroy();
    }
  });
});
