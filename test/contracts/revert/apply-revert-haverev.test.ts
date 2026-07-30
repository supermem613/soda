import nodeFs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

describe("sd revert apply revert contract", () => {
  // The edit and the delete travel in ONE pack. That is closer to real use than
  // two single-action packs, and it means apply has to re-apply both actions and
  // revert has to undo both, over one repository instead of two.
  it("restores both an edited and a deleted file to HEAD content after sd apply", async () => {
    const r = new RealSdRepo();
    try {
      r.commit("a.txt", "v1-head-content\n", "init");
      r.commit("gone.txt", "v1-head-content\n", "init gone");
      r.writeFile("a.txt", "v2-edited\n");
      nodeFs.rmSync(path.join(r.cwd, "gone.txt"), { force: true });

      const asg = await r.runSd(["assign", "-c", "default", "a.txt", "gone.txt"]);
      assert.equal(asg.status, 0, `setup: sd assign must succeed: ${asg.stdout}${asg.stderr}`);

      const dpk = path.join(r.cwd, "out.dpk");
      const dpkBackup = path.join(r.home, "out.dpk.bak");
      const pk = await r.runSd(["pack", "default", "-o", dpk]);
      assert.equal(pk.status, 0, `setup: sd pack must succeed: ${pk.stdout}${pk.stderr}`);
      assert.ok(nodeFs.existsSync(dpk), "setup: pack must write the dpk");
      nodeFs.copyFileSync(dpk, dpkBackup);

      const rv = await r.runSd(["revert", "-a"]);
      assert.equal(rv.status, 0, `setup: baseline sd revert -a must succeed: ${rv.stdout}${rv.stderr}`);
      assert.equal(r.readBytes("a.txt").toString("utf8"), "v1-head-content\n", "setup: baseline revert must restore HEAD content");
      assert.ok(nodeFs.existsSync(path.join(r.cwd, "gone.txt")), "setup: baseline revert must bring the deleted file back");
      nodeFs.copyFileSync(dpkBackup, dpk);

      const ap = await r.runSd(["apply", dpk]);
      assert.equal(ap.status, 0, `setup: sd apply must succeed: ${ap.stdout}${ap.stderr}`);
      const parsed = JSON.parse(ap.stdout);
      const cl = parsed.data[0].cl;
      assert.ok(typeof cl === "string" && cl.length > 0, `setup: apply must report a changelist: ${ap.stdout}`);
      assert.ok(!nodeFs.existsSync(path.join(r.cwd, "gone.txt")), "setup: apply must re-apply the delete and remove the file");

      const rv2 = await r.runSd(["revert", "-c", cl, "-a"]);
      assert.equal(rv2.status, 0, `setup: sd revert -c ${cl} -a must exit 0: ${rv2.stdout}${rv2.stderr}`);

      // The bug this guards: a have-revision that resolves to a commit rather
      // than a blob writes git commit-object text over the tracked file.
      const restoredEdit = r.readBytes("a.txt").toString("utf8");
      assert.ok(!restoredEdit.startsWith("tree "), `revert must not write git commit-object text into the file, got: ${restoredEdit.slice(0, 120)}`);
      assert.equal(restoredEdit, "v1-head-content\n", "revert must restore the file to its HEAD content");

      assert.ok(nodeFs.existsSync(path.join(r.cwd, "gone.txt")), "reverting a delete must restore the file to the worktree");
      const restoredDelete = r.readBytes("gone.txt").toString("utf8");
      assert.ok(!restoredDelete.startsWith("tree "), `revert must not write git commit-object text into the restored file, got: ${restoredDelete.slice(0, 120)}`);
      assert.equal(restoredDelete, "v1-head-content\n", "revert must restore the deleted file to its HEAD content");
    } finally {
      r.destroy();
    }
  });
});
