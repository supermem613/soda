// Real-git residual: have-revisions recorded by sd assign must name blobs, not commits.
// Assign/pack/apply lifecycle scenarios live under test/component/haverev-recorded-forms.test.ts.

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
    assert.match(
      f.haveRev,
      /^[0-9a-f]{40}$|^[0-9a-f]{64}$/,
      `${context}: have-revision for ${f.depotPath} must be 0, head, or object id, got ${f.haveRev}`,
    );
    const type = r.git(["cat-file", "-t", f.haveRev]).stdout.trim();
    assert.equal(
      type,
      "blob",
      `${context}: have-revision ${f.haveRev} for ${f.depotPath} must name a blob, but git reports ${type}`,
    );
  }
  return files.length;
}

describe("have-revision contract", () => {
  it("records only blob-shaped or sentinel have-revisions when assigning an edit, add, and delete", async () => {
    const r = new RealSdRepo();
    try {
      r.commit("a.txt", "v1\n", "init");
      r.commit("doomed.txt", "d1\n", "second");
      r.writeFile("a.txt", "v2\n");
      r.writeFile("added.txt", "new\n");
      nodeFs.rmSync(path.join(r.cwd, "doomed.txt"), { force: true });

      const asg = await r.runSd(["assign", "-c", "default", "a.txt", "added.txt", "doomed.txt"]);
      assert.equal(asg.status, 0, `setup: sd assign must succeed: ${asg.stdout}${asg.stderr}`);
      const assigned = assertHaveRevForms(r, "default", "auto-discovered edit");
      assert.equal(assigned, 3, "setup: the edit, the add and the delete should all be open");
    } finally {
      r.destroy();
    }
  });
});
