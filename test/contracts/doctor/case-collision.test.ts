// AUDIT KEEP_REAL_GIT: doctor must see real case-fold collision; MemoryPal cannot host it
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract: sd doctor must flag an index case collision as a structural
// issue and hint the -f resolution, and must NEVER auto-resolve it, because the
// fix rewrites HEAD and only the explicit `sd revert <path> -f` may do that.

interface DoctorRecord {
  name: string;
  ok: boolean;
  detail: string;
  hint?: string;
  issueKind?: string;
  path?: string;
}

function seedCollision(r: RealSdRepo): void {
  r.commit("dir/README.md", "AAA\n", "seed readme");
  const blob = r.git(["hash-object", "-w", "--stdin"], { input: Buffer.from("BBB\n") }).stdout.trim();
  r.git(["update-index", "--add", "--cacheinfo", `100644,${blob},dir/readme.md`]);
  r.git(["commit", "-qm", "add case-only sibling"]);
}

function caseCollisionRecord(stdout: string): DoctorRecord | undefined {
  const data = (JSON.parse(stdout) as { data: DoctorRecord[] }).data;
  return data.find((rec) => rec.issueKind === "case-collision" && rec.path === "dir/readme.md");
}

describe("sd doctor surfaces a case collision read-only", () => {
  // Both halves observe the same unresolved collision and neither mutates, so
  // they share one fixture: the read-only report, then the --fix run that must
  // still refuse. Seeding a collision costs a real repo plus four git calls.
  it("flags the collision and refuses to auto-resolve it, with or without --fix", async () => {
    const r = new RealSdRepo();
    try {
      seedCollision(r);
      const head = r.git(["rev-parse", "HEAD"]).stdout.trim();

      const report = await r.runSd(["doctor"]);
      const rec = caseCollisionRecord(report.stdout);
      assert.ok(rec, `sd doctor must flag the case collision: ${report.stdout}`);
      assert.equal(rec?.ok, false, "an unresolved case collision must report ok:false");
      assert.ok(rec?.hint?.includes("sd revert dir/readme.md -f"), `the record must hint the -f resolution: ${JSON.stringify(rec)}`);
      assert.notEqual(r.porcelain("dir/readme.md"), "", "sd doctor must not mutate the worktree");

      // --fix may repair other issues, but never this one: resolving it rewrites
      // HEAD, and only an explicit `sd revert <path> -f` may do that.
      const fix = await r.runSd(["doctor", "--fix"]);
      const fixed = caseCollisionRecord(fix.stdout);
      assert.ok(fixed, `sd doctor --fix must still flag the case collision: ${fix.stdout}`);
      assert.equal(fixed?.ok, false, "doctor --fix must not report the collision resolved");
      assert.equal(r.git(["rev-parse", "HEAD"]).stdout.trim(), head, "sd doctor --fix must not rewrite HEAD");
    } finally {
      r.destroy();
    }
  });
});
