// AUDIT KEEP_REAL_GIT: doctor detect/fix real autocrlf phantom; same status/diff split MemoryPal cannot show
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract: `sd doctor --fix` must detect and repair a phantom-dirty
// working tree. Under core.autocrlf=true a tracked file whose committed blob is
// LF-normalized but whose worktree bytes are raw LF is reported modified by
// `git status` while `git diff HEAD` is empty. Such a phantom blocks a native
// fast-forward yet soda's own model treats the tree as clean, so before this
// audit `sd doctor --fix` found nothing to repair and left the tree dirty.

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
  it("detects and restores an autocrlf phantom under --fix", async () => {
    const r = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      // Seed the tracked file with CRLF content. autocrlf=true stores an
      // LF-normalized blob; the native checkout form is CRLF.
      r.commit("conf.txt", "a\r\nb\r\n", "seed");

      // Make conf.txt phantom-dirty: write the raw LF blob form so git flags it
      // modified even though it is byte-identical to HEAD after filters.
      r.writeFile("conf.txt", "a\nb\n");
      assert.notEqual(r.porcelain("conf.txt"), "", "precondition: git must report the phantom path as modified");
      assert.equal(
        r.git(["diff", "--quiet", "HEAD", "--", "conf.txt"]).status,
        0,
        "precondition: the phantom path must have an empty diff against HEAD",
      );

      const fix = await r.runSd(["doctor", "--fix"]);
      const data = (JSON.parse(fix.stdout) as { data: DoctorRecord[] }).data;
      const repaired = data.find(
        (record) => record.issueKind === "phantom-dirty" && record.path === "conf.txt" && record.ok === true,
      );
      assert.ok(
        repaired,
        `sd doctor --fix must report a repaired phantom-dirty record for conf.txt: ${JSON.stringify(data)}`,
      );
      assert.equal(repaired?.fixStatus, "restored", "the phantom-dirty record must report it was restored");
      assert.equal(r.porcelain("conf.txt"), "", "the worktree must be clean after sd doctor --fix");
    } finally {
      r.destroy();
    }
  });

  it("reports a phantom-dirty worktree without --fix and leaves it untouched", async () => {
    const r = new RealSdRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      r.commit("conf.txt", "a\r\nb\r\n", "seed");
      r.writeFile("conf.txt", "a\nb\n");

      const report = await r.runSd(["doctor"]);
      const data = (JSON.parse(report.stdout) as { data: DoctorRecord[] }).data;
      const flagged = data.find((record) => record.issueKind === "phantom-dirty" && record.path === "conf.txt");
      assert.ok(flagged, `sd doctor must flag the phantom-dirty path: ${JSON.stringify(data)}`);
      assert.equal(flagged?.ok, false, "the un-fixed phantom-dirty record must report ok:false");
      assert.notEqual(r.porcelain("conf.txt"), "", "sd doctor without --fix must not mutate the worktree");
    } finally {
      r.destroy();
    }
  });
});
