import nodeFs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

describe("sd revert apply revert contract", () => {
  it("sd revert restores HEAD content after sd apply", async () => {
    const r = new RealSdRepo();
    try {
      r.commit("a.txt", "v1-head-content\n", "init");
      r.writeFile("a.txt", "v2-edited\n");

      const asg = await r.runSd(["assign", "-c", "default", "a.txt"]);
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
      nodeFs.copyFileSync(dpkBackup, dpk);

      const ap = await r.runSd(["apply", dpk]);
      assert.equal(ap.status, 0, `setup: sd apply must succeed: ${ap.stdout}${ap.stderr}`);
      const parsed = JSON.parse(ap.stdout);
      const cl = parsed.data[0].cl;
      assert.ok(typeof cl === "string" && cl.length > 0, `setup: apply must report a changelist: ${ap.stdout}`);

      const rv2 = await r.runSd(["revert", "-c", cl, "-a"]);
      assert.equal(rv2.status, 0, `setup: sd revert -c ${cl} -a must exit 0: ${rv2.stdout}${rv2.stderr}`);

      const restored = r.readBytes("a.txt").toString("utf8");
      assert.ok(!restored.startsWith("tree "), `revert must not write git commit-object text into the file, got: ${restored.slice(0, 120)}`);
      assert.equal(restored, "v1-head-content\n", "revert must restore the file to its HEAD content");
    } finally {
      r.destroy();
    }
  });
});
