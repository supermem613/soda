import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import os from "node:os";
import path from "node:path";

import { resolveGitDir } from "../../../src/git/head.js";
import { writeFullIndexViaFs } from "../../../src/git/indexWrite.js";
import { lookupBlobAt } from "../../../src/git/plumbing.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

// sd sidequest finish folds the committed stream tip. Cleanliness compares each
// dirty path's clean-filtered hash to HEAD's blob OID (pathEqualsHead), so a
// worktree that differs from HEAD only in raw bytes but hashes back to the
// committed blob is clean. Finish propagates the committed blob, never raw
// worktree bytes. Production PAL so autocrlf filters are live.

/** Point a linked sidequest worktree at tip without `reset --hard` (SETUP spawn). */
function placeSidequestAtTip(
  sqPath: string,
  tipCommit: string,
  tipBlob: string,
): void {
  const gitDir = resolveGitDir(sqPath);
  // Detached HEAD at tip; index+worktree only need conf.txt for this seed.
  nodeFs.writeFileSync(path.join(gitDir, "HEAD"), `${tipCommit}\n`);
  nodeFs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\nkeep\n");
  const written = writeFullIndexViaFs(sqPath, [
    { mode: 0o100644, oidHex: tipBlob, path: "conf.txt" },
  ]);
  assert.ok(written && written.status === 0, "FS index write for tip conf.txt");
}

describe("sd sidequest finish propagates committed blobs, tolerating worktree drift", () => {
  it("folds the committed tip blob even when the sidequest worktree has spurious EOL drift", async () => {
    const r = new RealSdRepo({ seed: "finish-blob" });
    const meta = r.finishBlobMeta;
    assert.ok(meta, "finish-blob seed exposes tip OIDs");
    const root = nodeFs.realpathSync(nodeFs.mkdtempSync(path.join(os.tmpdir(), "soda-finish-guarantee-")));
    try {
      const start = await r.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      // Stream tip + worktree at prebuilt tip via FS only (no reset --hard SETUP).
      // Earlier product-side FS place raised finish PRODUCT spawns; this is SETUP.
      const streamRef = path.join(r.cwd, ".git", "refs", "sd", "streams", "feat");
      nodeFs.mkdirSync(path.dirname(streamRef), { recursive: true });
      nodeFs.writeFileSync(streamRef, `${meta.tipCommit}\n`);
      placeSidequestAtTip(sqPath, meta.tipCommit, meta.tipBlob);

      // LF worktree bytes for the tip path: status sees dirty; clean hash == tip blob.
      nodeFs.writeFileSync(path.join(sqPath, "conf.txt"), "sidequest\nkeep\n");

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(
        finish.status,
        0,
        `finish must tolerate a byte-drifted path that hashes back to HEAD: ${finish.stderr || finish.stdout}`,
      );

      // Loose HEAD tree lookup — no rev-parse BOUNDARY spawn after finish.
      const mergedOid = lookupBlobAt("HEAD", "conf.txt", r.cwd);
      assert.equal(mergedOid, meta.tipBlob, "finish propagates the committed tip blob, not worktree bytes");
    } finally {
      r.destroy();
      nodeFs.rmSync(root, { recursive: true, force: true });
    }
  });
});
