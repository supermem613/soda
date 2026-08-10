// Real-git residual: revert must not materialize commit-object text when a have-revision
// is a commit oid shaped like a blob id. Full apply/revert lifecycle lives under
// test/component/apply-revert-haverev.test.ts. worktreeForm also rejects the "head" sentinel
// in materialize-blob-id-guard.test.ts.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import nodeFs from "node:fs";

import { RealSdRepo } from "../../support/realSdRepo.js";

describe("sd revert apply revert contract", () => {
  it("refuses to restore from a have-revision that names a commit object", async () => {
    const r = new RealSdRepo();
    try {
      r.commit("a.txt", "v1-head-content\n", "init");
      r.writeFile("a.txt", "v2-edited\n");
      const asg = await r.runSd(["assign", "-c", "default", "a.txt"]);
      assert.equal(asg.status, 0, `setup: sd assign must succeed: ${asg.stdout}${asg.stderr}`);

      const commitSha = r.git(["rev-parse", "HEAD"]).stdout.trim();
      assert.match(commitSha, /^[0-9a-f]{40}$/);
      assert.equal(r.git(["cat-file", "-t", commitSha]).stdout.trim(), "commit");

      const pending = r.readPending();
      const entry = pending.changelists.default.files.find((f) =>
        String(f.depotPath).replace(/\\/g, "/").endsWith("a.txt"),
      );
      assert.ok(entry, "setup: pending must list a.txt");
      entry.haveRev = commitSha;

      const dir = path.join(r.cwd, ".sd", "worktrees");
      const entries = nodeFs.readdirSync(dir);
      assert.equal(entries.length, 1);
      nodeFs.writeFileSync(path.join(dir, entries[0], "pending.json"), JSON.stringify(pending, null, 2));

      const before = r.readBytes("a.txt").toString("utf8");
      const rv = await r.runSd(["revert", "a.txt"]);
      const after = r.readBytes("a.txt").toString("utf8");
      assert.ok(
        !after.startsWith("tree "),
        `revert must not write git commit-object text into the file, got: ${after.slice(0, 120)}`,
      );
      if (rv.status === 0) {
        assert.equal(after, "v1-head-content\n", "if revert succeeds it must restore blob content, not a commit");
      } else {
        assert.equal(after, before, "a failed revert must not rewrite the worktree with commit text");
      }
    } finally {
      r.destroy();
    }
  });
});
