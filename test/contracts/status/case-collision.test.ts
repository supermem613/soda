// AUDIT KEEP_REAL_GIT: status must report real case-fold collision without auto-open
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract: on a case-insensitive filesystem two tracked entries that
// differ only by case cannot both materialize. The one physical file then
// reports as a spurious edit against its sibling's committed blob. Status must
// NOT auto-open that phantom edit and MUST name the collision structurally with
// the -f resolution hint.

interface StatusData {
  summary: { clean: boolean; opened: number };
  files: { path: string; action: string }[];
  caseCollisions?: { path: string; dir: string; variants: string[]; dirtyPath: string; hint: string }[];
}

function seedCollision(r: RealSdRepo): void {
  // dir/README.md is the physical file (blob AAA). Force a case-only sibling
  // dir/readme.md (blob BBB) straight into index+HEAD so the tree carries two
  // entries a case-insensitive checkout can never both hold.
  r.commit("dir/README.md", "AAA\n", "seed readme");
  const blob = r.git(["hash-object", "-w", "--stdin"], { input: Buffer.from("BBB\n") }).stdout.trim();
  r.git(["update-index", "--add", "--cacheinfo", `100644,${blob},dir/readme.md`]);
  r.git(["commit", "-qm", "add case-only sibling"]);
}

describe("sd status surfaces a case collision without lying", () => {
  it("does not auto-open the collision sibling and reports it structurally", async () => {
    const r = new RealSdRepo();
    try {
      seedCollision(r);
      assert.notEqual(r.porcelain("dir/readme.md"), "", "precondition: git must report the collision sibling as modified");

      const res = await r.runSd(["status"]);
      const data = (JSON.parse(res.stdout) as { data: StatusData }).data;

      const opened = data.files.map((f) => f.path.split("\\").join("/").toLowerCase());
      assert.ok(
        !opened.includes("dir/readme.md"),
        `status must not auto-open the collision sibling: ${JSON.stringify(data.files)}`,
      );

      const collisions = Array.isArray(data.caseCollisions) ? data.caseCollisions : [];
      const collision = collisions.find((c) => c.path === "dir/readme.md");
      assert.ok(collision, `status must surface a caseCollisions record: ${JSON.stringify(collisions)}`);
      assert.deepEqual([...collision.variants].sort(), ["dir/README.md", "dir/readme.md"]);
      assert.equal(collision.dirtyPath, "dir/readme.md", "the dirty variant mismatches the physical file");
      assert.equal(collision.hint, "sd revert dir/readme.md -f");
      assert.equal(data.summary.clean, false, "a repo with an unresolved case collision is not clean");
    } finally {
      r.destroy();
    }
  });
});
