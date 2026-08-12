import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { writeLocalAutocrlf } from "../git/plain-seed.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

// `sd sidequest finish` folds the committed stream tip, and its cleanliness
// gate compares each dirty path's clean-filtered hash to HEAD's blob OID
// (pathEqualsHead), so a worktree that differs from HEAD only in raw bytes but
// hashes back to the committed blob is treated as clean. That is what keeps an
// EOL-form difference in the working tree from blocking finish: finish
// propagates the committed blob, never the raw worktree bytes. Runs under the
// production PAL (real git) so autocrlf filters are live.

describe("sd sidequest finish propagates committed blobs, tolerating worktree drift", () => {
  it("folds the committed tip blob even when the sidequest worktree has spurious EOL drift", async () => {
    const r = new RealSdRepo({ seed: "plain" });
    writeLocalAutocrlf(r.cwd, "true");
    const root = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-finish-guarantee-")));
    try {
      // Base commit on the origin's default stream. autocrlf stores an LF blob;
      // the native checkout form is CRLF.
      r.commit("conf.txt", "base\r\nkeep\r\n", "seed");

      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      // Seed the sidequest tip with a real commit, but point core.hooksPath at an
      // empty dir for the fixture commit + stream tip move. The managed interlock
      // hooks are not under test here; baseline paid ~8s+ on pre-commit /
      // reference-transaction shell startup for this setup alone.
      const emptyHooks = nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-empty-hooks-"));
      nodeFs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\r\nkeep\r\n");
      const add = r.gitIn(sqPath, ["add", "conf.txt"]);
      assert.equal(add.status, 0, add.stderr || add.stdout);
      const commit = r.gitIn(sqPath, [
        "-c",
        `core.hooksPath=${emptyHooks}`,
        "commit",
        "-qm",
        "sidequest work",
      ]);
      assert.equal(commit.status, 0, commit.stderr || commit.stdout);
      const tipCommit = r.gitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();
      assert.match(tipCommit, /^[0-9a-f]{40}$/, "resolved the sidequest commit");
      // Detached worktree commit does not advance refs/sd/streams/<name>.
      const force = r.git([
        "-c",
        `core.hooksPath=${emptyHooks}`,
        "update-ref",
        "refs/sd/streams/feat",
        tipCommit,
      ]);
      assert.equal(force.status, 0, force.stderr || force.stdout);
      nodeFs.rmSync(emptyHooks, { recursive: true, force: true });

      // The committed tip blob for the path: this is the content finish must fold.
      const tipOid = r.git(["rev-parse", "refs/sd/streams/feat:conf.txt"]).stdout.trim();
      assert.match(tipOid, /^[0-9a-f]{40}$/, "resolved the committed sidequest tip blob");

      // Write the blob's LF bytes straight into the worktree, bypassing the
      // CRLF smudge, so the path differs from HEAD only in EOL form. git now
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
