// MemoryPal scenario: apply then revert restores edit+delete without poison.
// Includes poisoned commit-oid haveRev refuse (former contract residual).

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

import { TestRepo } from "./harness.js";
import { changeArchivePath } from "../support/archivePath.js";

describe("sd apply/revert have-rev restore under MemoryPal", () => {
  it("restores both an edited and a deleted file after sd apply", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1-head-content\n", "init"], ["gone.txt", "v1-head-content\n", "init gone"]] });
    try {
      assert.equal((await r.open("edit", ["a.txt"], { content: "v2-edited\n" })).status, 0);
      assert.equal((await r.open("delete", ["gone.txt"])).status, 0);

      const dpk = changeArchivePath(r);
      const pk = await r.runSd(["pack", "default", "-o", dpk]);
      assert.equal(pk.status, 0, pk.stderr || pk.stdout);

      const rv = await r.runSd(["revert", "-a"]);
      assert.equal(rv.status, 0, rv.stderr || rv.stdout);
      assert.equal(r.readFile("a.txt"), "v1-head-content\n");
      assert.ok(r.exists("gone.txt"));

      const ap = await r.runSd(["apply", dpk]);
      assert.equal(ap.status, 0, ap.stderr || ap.stdout);
      const cl = /* SAFETY: asserted as string. */ JSON.parse(ap.stdout).data[0].cl as string;
      assert.ok(isRuntimeString(cl) && cl.length > 0);
      assert.ok(!r.exists("gone.txt"));

      const rv2 = await r.runSd(["revert", "-c", cl, "-a"]);
      assert.equal(rv2.status, 0, rv2.stderr || rv2.stdout);

      const restoredEdit = r.readFile("a.txt");
      assert.ok(!restoredEdit.startsWith("tree "), "revert must not write commit-object text");
      assert.equal(restoredEdit, "v1-head-content\n");
      assert.ok(r.exists("gone.txt"));
      const restoredDelete = r.readFile("gone.txt");
      assert.ok(!restoredDelete.startsWith("tree "));
      assert.equal(restoredDelete, "v1-head-content\n");
    } finally {
      r.destroy();
    }
  });

  it("refuses to restore from a have-revision that names a commit object", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1-head-content\n", "init"]] });
    try {
      r.writeFile("a.txt", "v2-edited\n");
      const asg = await r.runSd(["assign", "-c", "default", "a.txt"]);
      assert.equal(asg.status, 0, `setup: sd assign must succeed: ${asg.stdout}${asg.stderr}`);

      const commitSha = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.match(commitSha, /^[0-9a-f]{40}$/);
      assert.equal(r.runGit(["cat-file", "-t", commitSha]).stdout.trim(), "commit");

      const pending = r.readPending();
      const entry = pending.changelists.default.files.find((f) =>
        String(f.depotPath).replace(/\\/g, "/").endsWith("a.txt"),
      );
      assert.ok(entry, "setup: pending must list a.txt");
      entry.haveRev = commitSha;

      const dir = path.join(r.cwd, ".sd", "worktrees");
      const entries = fs.readdirSync(dir);
      assert.equal(entries.length, 1);
      fs.writeFileSync(path.join(dir, entries[0], "pending.json"), JSON.stringify(pending, null, 2));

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
