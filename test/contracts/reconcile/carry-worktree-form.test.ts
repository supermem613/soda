import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract for the stream carry path. Pulling a stream rebases it onto
// the advanced default branch: pending uncommitted work is captured, the tree is
// cleaned to HEAD, and the work is re-applied on the new base with a three-way
// merge.
//
// All three sides of that merge must be in one byte form. Under core.autocrlf
// the committed blob is LF while the worktree is CRLF, so capturing HEAD as a
// raw blob makes every line of the pending edit look changed. The merge then
// resolves against a base that does not match the worktree, and the carried edit
// is lost or spuriously conflicted. The rebase here touches a different file
// than the pending edit, so a correct carry re-applies it untouched, in CRLF.

describe("stream carry keeps pending work in the worktree's checkout form", () => {
  it("carries a pending CRLF edit across a stream rebase without losing or mangling it", async () => {
    const r = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      r.commit("base.txt", "L1\r\n", "seed base");
      r.commit("carry.txt", "1\r\n2\r\n3\r\n4\r\n5\r\n", "seed carry");
      r.git(["branch", "-M", "main"]);

      const stream = await r.runSd(["stream", "feature-x"]);
      assert.equal(stream.status, 0, `setup: sd stream feature-x: ${stream.stderr || stream.stdout}`);
      r.writeFile("base.txt", "L1\r\nSTREAM\r\n");
      const openStream = await r.runSd(["assign", "-c", "default", "base.txt"]);
      assert.equal(openStream.status, 0, `setup: sd assign base.txt: ${openStream.stderr || openStream.stdout}`);
      const streamCommit = await r.runSd(["submit", "-d", "stream edit"]);
      assert.equal(streamCommit.status, 0, `setup: sd submit stream edit: ${streamCommit.stderr || streamCommit.stdout}`);

      // Advance the default branch on the SAME file the pending edit will touch,
      // but on a different line, so the carry is a genuine three-way merge.
      const toDefault = await r.runSd(["stream", "default"]);
      assert.equal(toDefault.status, 0, `setup: sd stream default: ${toDefault.stderr || toDefault.stdout}`);
      r.writeFile("carry.txt", "1\r\n2\r\n3\r\n4\r\nFIVE\r\n");
      const openMain = await r.runSd(["assign", "-c", "default", "carry.txt"]);
      assert.equal(openMain.status, 0, `setup: sd assign carry.txt: ${openMain.stderr || openMain.stdout}`);
      const mainCommit = await r.runSd(["submit", "-d", "main edit"]);
      assert.equal(mainCommit.status, 0, `setup: sd submit main edit: ${mainCommit.stderr || mainCommit.stdout}`);

      const backToStream = await r.runSd(["stream", "feature-x"]);
      assert.equal(backToStream.status, 0, `setup: sd stream feature-x again: ${backToStream.stderr || backToStream.stdout}`);

      // Pending, uncommitted, on the first line of the same file the incoming
      // commit changed on its last line.
      r.writeFile("carry.txt", "ONE\r\n2\r\n3\r\n4\r\n5\r\n");
      assert.equal(
        r.readBytes("carry.txt").toString("utf8"),
        "ONE\r\n2\r\n3\r\n4\r\n5\r\n",
        "setup: the pending edit is written in the worktree's CRLF form",
      );

      const pull = await r.runSd(["pull"]);
      assert.equal(pull.status, 0, `sd pull must carry pending work across the rebase: ${pull.stderr || pull.stdout}`);

      const carried = r.readBytes("carry.txt").toString("utf8");
      assert.ok(
        !carried.includes("<<<<<<<"),
        `a pending edit on a different line than the incoming change must not conflict; got ${JSON.stringify(carried)}`,
      );
      assert.equal(
        carried,
        "ONE\r\n2\r\n3\r\n4\r\nFIVE\r\n",
        "the carried edit and the incoming change must both survive, in CRLF checkout form",
      );
    } finally {
      r.destroy();
    }
  });
});
