// This invariant pins the safety argument for the have-revision shape guard. Every have-revision that soda records in pending must be 0, the head sentinel, or an object id that names a blob, never a commit.

import nodeFs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

function assertHaveRevForms(r: RealSdRepo, cl: string, context: string): number {
  const pending = r.readPending();
  const files = pending.changelists[cl]?.files ?? [];
  assert.ok(files.length > 0, `${context}: expected at least one recorded file in changelist ${cl}`);
  for (const f of files) {
    if (f.haveRev === "0" || f.haveRev.toLowerCase() === "head") {
      continue;
    }
    assert.match(f.haveRev, /^[0-9a-f]{40}$|^[0-9a-f]{64}$/, `${context}: have-revision for ${f.depotPath} must be 0, the head sentinel, or an object id, got ${f.haveRev}`);
    const type = r.git(["cat-file", "-t", f.haveRev]).stdout.trim();
    assert.equal(type, "blob", `${context}: have-revision ${f.haveRev} for ${f.depotPath} must name a blob, but git reports ${type}`);
  }
  return files.length;
}

describe("have-revision contract", () => {
  it("records only blob-shaped have-revisions for auto-discovered edits", async () => {
    const r = new RealSdRepo();
    try {
      r.commit("a.txt", "v1\n", "init");
      r.commit("b.txt", "b1\n", "second");
      r.writeFile("a.txt", "v2\n");
      const asg = await r.runSd(["assign", "-c", "default", "a.txt"]);
      assert.equal(asg.status, 0, `setup: sd assign must succeed: ${asg.stdout}${asg.stderr}`);
      const n = assertHaveRevForms(r, "default", "auto-discovered edit");
      assert.equal(n, 1, "setup: exactly one file should be open");
    } finally {
      r.destroy();
    }
  });

  it("records only blob-shaped or sentinel have-revisions for an applied pack", async () => {
    const r = new RealSdRepo();
    try {
      r.commit("a.txt", "v1\n", "init");
      r.commit("doomed.txt", "d1\n", "second");
      r.writeFile("a.txt", "v2\n");
      r.writeFile("added.txt", "new\n");
      nodeFs.rmSync(path.join(r.cwd, "doomed.txt"), { force: true });
      const asg = await r.runSd(["assign", "-c", "default", "a.txt", "added.txt", "doomed.txt"]);
      assert.equal(asg.status, 0, `setup: sd assign must succeed: ${asg.stdout}${asg.stderr}`);
      const dpk = path.join(r.cwd, "out.dpk");
      const bak = path.join(r.home, "inv.dpk.bak");
      const pk = await r.runSd(["pack", "default", "-o", dpk]);
      assert.equal(pk.status, 0, `setup: sd pack must succeed: ${pk.stdout}${pk.stderr}`);
      nodeFs.copyFileSync(dpk, bak);
      const rv = await r.runSd(["revert", "-a"]);
      assert.equal(rv.status, 0, `setup: baseline sd revert -a must succeed: ${rv.stdout}${rv.stderr}`);
      nodeFs.copyFileSync(bak, dpk);
      const ap = await r.runSd(["apply", dpk]);
      assert.equal(ap.status, 0, `setup: sd apply must succeed: ${ap.stdout}${ap.stderr}`);
      const cl = JSON.parse(ap.stdout).data[0].cl;
      assert.ok(typeof cl === "string" && cl.length > 0, `setup: apply must report a changelist: ${ap.stdout}`);
      const n = assertHaveRevForms(r, cl, "applied pack");
      assert.ok(n >= 3, `setup: expected at least three recorded files in the applied changelist, got ${n}`);
    } finally {
      r.destroy();
    }
  });
});
