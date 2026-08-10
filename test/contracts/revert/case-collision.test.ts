// AUDIT KEEP_REAL_GIT: case-fold FS collision; only -f may rewrite HEAD
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract: a case-insensitive filesystem cannot hold two tracked
// entries that differ only by case, so one is permanently git-dirty. Only the
// explicit `sd revert <path> -f` may resolve it, by committing the removal of
// the colliding index entry and rewriting HEAD. Without -f the revert must fail
// loudly and leave HEAD and the tree untouched. Bulk `sd revert -a` / `.` must
// never rewrite HEAD, because dropping a committed entry is not a bulk revert.

function seedCollision(r: RealSdRepo): void {
  r.commit("dir/README.md", "AAA\n", "seed readme");
  const blob = r.git(["hash-object", "-w", "--stdin"], { input: Buffer.from("BBB\n") }).stdout.trim();
  r.git(["update-index", "--add", "--cacheinfo", `100644,${blob},dir/readme.md`]);
  r.git(["commit", "-qm", "add case-only sibling"]);
}

function headSha(r: RealSdRepo): string {
  return r.git(["rev-parse", "HEAD"]).stdout.trim();
}

describe("sd revert resolves a case collision only under -f", () => {
  // One collision, three attempts, in the only order that keeps them
  // independent: the two that must change nothing run first, then the one that
  // must resolve it. Seeding costs a real repo plus four git calls, so all three
  // share a fixture rather than rebuilding it.
  it("refuses without -f and under bulk -a, and resolves only with -f", async () => {
    const r = new RealSdRepo();
    try {
      seedCollision(r);
      const before = headSha(r);
      const dirtyBefore = r.git(["status", "--porcelain"]).stdout.trim();
      assert.notEqual(dirtyBefore, "", "the collision must be git-dirty before resolution");

      // Without -f: fails loudly, changes nothing.
      const bare = await r.runSd(["revert", "dir/readme.md"]);
      assert.notEqual(bare.status, 0, `sd revert without -f must fail on a case collision: ${bare.stdout}${bare.stderr}`);
      assert.equal(headSha(r), before, "a failed revert must not rewrite HEAD");
      assert.equal(r.git(["status", "--porcelain"]).stdout.trim(), dirtyBefore, "a failed revert must not mutate the tree");

      // Bulk revert: dropping a committed entry is not a bulk operation.
      await r.runSd(["revert", "-a"]);
      assert.equal(headSha(r), before, "bulk revert -a must never touch a committed case collision");

      // Explicit -f: the only path allowed to rewrite HEAD.
      const res = await r.runSd(["revert", "dir/readme.md", "-f"]);
      assert.equal(res.status, 0, `sd revert -f must succeed: ${res.stdout}${res.stderr}`);

      assert.equal(r.git(["status", "--porcelain"]).stdout.trim(), "", "sd revert -f must leave the tree clean");
      assert.notEqual(headSha(r), before, "sd revert -f must rewrite HEAD");

      const tracked = r.git(["ls-tree", "-r", "--name-only", "HEAD"]).stdout;
      assert.ok(!tracked.split(/\r?\n/).includes("dir/readme.md"), `HEAD must no longer track the colliding entry: ${tracked}`);
      assert.ok(tracked.split(/\r?\n/).includes("dir/README.md"), `HEAD must keep the surviving entry: ${tracked}`);
    } finally {
      r.destroy();
    }
  });
});
