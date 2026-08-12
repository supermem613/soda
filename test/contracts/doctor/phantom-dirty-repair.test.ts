import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract: `sd doctor` must detect an autocrlf phantom-dirty path,
// leave it untouched without fix, and restore it under fix. Under
// core.autocrlf=true a tracked file whose committed blob is LF-normalized but
// whose worktree bytes are raw LF is reported modified by `git status` while
// `git diff HEAD` is empty. MemoryPal cannot host that status/diff split.

interface DoctorRecord {
  name: string;
  ok: boolean;
  detail: string;
  issueKind?: string;
  path?: string;
  action?: string;
  fixStatus?: string;
}

describe("sd doctor repairs a phantom-dirty working tree", () => {
  // Report-then-fix is one progression on one phantom. A second RealSdRepo
  // only rebuilt the same seed.
  it("reports a phantom without fix, then restores it under fix", async () => {
    // Zero-git tip: conf.txt CRLF under autocrlf=true (LF blob in object DB).
    const r = new RealSdRepo({ seed: "autocrlf-phantom" });
    try {
      // Make conf.txt phantom-dirty: write the raw LF blob form so git flags it
      // modified even though it is byte-identical to HEAD after filters.
      r.writeFile("conf.txt", "a\nb\n");
      assert.notEqual(r.porcelain("conf.txt"), "", "precondition: git must report the phantom path as modified");
      assert.equal(
        r.git(["diff", "--quiet", "HEAD", "--", "conf.txt"]).status,
        0,
        "precondition: the phantom path must have an empty diff against HEAD",
      );

      const report = await r.runSd(["doctor"]);
      const reportData = (JSON.parse(report.stdout) as { data: DoctorRecord[] }).data;
      const flagged = reportData.find((record) => record.issueKind === "phantom-dirty" && record.path === "conf.txt");
      assert.ok(flagged, `sd doctor must flag the phantom-dirty path: ${JSON.stringify(reportData)}`);
      assert.equal(flagged?.ok, false, "the un-fixed phantom-dirty record must report ok:false");
      // Report must not smudge: keep the planted LF phantom bytes (no status BOUNDARY spawn).
      assert.equal(r.readBytes("conf.txt").toString("utf8"), "a\nb\n", "sd doctor without fix must not mutate the worktree");

      const fix = await r.runSd(["doctor", "fix"]);
      const fixData = (JSON.parse(fix.stdout) as { data: DoctorRecord[] }).data;
      const repaired = fixData.find(
        (record) => record.issueKind === "phantom-dirty" && record.path === "conf.txt" && record.ok === true,
      );
      assert.ok(
        repaired,
        `sd doctor fix must report a repaired phantom-dirty record for conf.txt: ${JSON.stringify(fixData)}`,
      );
      assert.equal(repaired?.fixStatus, "restored", "the phantom-dirty record must report it was restored");
      // Restored tip under autocrlf is CRLF smudge of the LF blob — filter-clean without porcelain.
      assert.equal(r.readBytes("conf.txt").toString("utf8"), "a\r\nb\r\n", "the worktree must be smudge-clean after sd doctor fix");
    } finally {
      r.destroy();
    }
  });
});
