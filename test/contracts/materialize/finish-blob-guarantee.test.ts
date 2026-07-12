import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Regression lock for the B2 guarantee (TDD-exempt: characterizes existing
// correct behavior, no production change). `sd sidequest finish` folds the
// COMMITTED stream tip, and its cleanliness gate compares each dirty path's
// clean-filtered hash to HEAD's blob OID (pathEqualsHead), so a worktree that
// only drifts in raw bytes but hashes back to the committed blob is tolerated.
// This is what makes the observed EOL "drift" harmless: finish propagates the
// committed blob, never the raw worktree bytes. Runs under the production PAL
// (real git) so autocrlf filters are live.

describe("sd sidequest finish propagates committed blobs, tolerating worktree drift", () => {
  it("folds the committed tip blob even when the sidequest worktree has spurious EOL drift", async () => {
    const r = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    const root = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-finish-guarantee-")));
    try {
      // Base commit on the origin's default stream. autocrlf stores an LF blob;
      // the native checkout form is CRLF.
      r.commit("conf.txt", "base\r\nkeep\r\n", "seed");

      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      // Commit the sidequest's change so it lives in a real commit.
      nodeFs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\r\nkeep\r\n");
      assert.equal((await r.runSdIn(sqPath, ["assign", "-c", "default", "conf.txt"])).status, 0, "open the edit");
      const submit = await r.runSdIn(sqPath, ["submit", "-d", "sidequest work"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      // The committed tip blob for the path: this is the content finish must fold.
      const tipOid = r.git(["rev-parse", "refs/sd/streams/feat:conf.txt"]).stdout.trim();
      assert.match(tipOid, /^[0-9a-f]{40}$/, "resolved the committed sidequest tip blob");

      // Simulate the raw-write drift the fix removes: write the blob's LF bytes
      // straight into the sidequest worktree, bypassing the CRLF smudge. git now
      // reports the path modified, but its clean-filtered hash still equals the
      // committed blob OID.
      nodeFs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\nkeep\n");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(
        finish.status,
        0,
        `finish must tolerate a byte-drifted path that hashes back to HEAD: ${finish.stderr || finish.stdout}`,
      );

      // The merge folded into the origin carries the committed blob OID, proving
      // the raw worktree bytes were never the source of the propagated content.
      const mergedOid = r.git(["rev-parse", "HEAD:conf.txt"]).stdout.trim();
      assert.equal(mergedOid, tipOid, "finish propagates the committed tip blob, not worktree bytes");
    } finally {
      r.destroy();
      nodeFs.rmSync(root, { recursive: true, force: true });
    }
  });
});
