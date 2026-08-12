import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { RealSdRepo } from "../../support/realSdRepo.js";

// Real-git contract cluster: case-fold collision on one shared fixture.
// Status, doctor, and revert all need the same physical collision. Seed once.
// Read-only pins run first. Mutating revert -f runs last.

interface StatusData {
  summary: { clean: boolean; opened: number };
  files: { path: string; action: string }[];
  caseCollisions?: { path: string; dir: string; variants: string[]; dirtyPath: string; hint: string }[];
}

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

function headSha(r: RealSdRepo): string {
  return r.git(["rev-parse", "HEAD"]).stdout.trim();
}

function caseCollisionRecord(stdout: string): DoctorRecord | undefined {
  const data = (JSON.parse(stdout) as { data: DoctorRecord[] }).data;
  return data.find((rec) => rec.issueKind === "case-collision" && rec.path === "dir/readme.md");
}

describe("case-fold collision: status + doctor + revert on one fixture", () => {
  it("surfaces read-only pins, refuses unsafe reverts, and resolves only with -f", async () => {
    // Plain tip drops empty-root init SETUP; collision seed still needs real git.
    const r = new RealSdRepo({ seed: "plain" });
    try {
      seedCollision(r);
      const before = headSha(r);
      const dirtyBefore = r.git(["status", "--porcelain"]).stdout.trim();
      assert.notEqual(dirtyBefore, "", "precondition: collision must be git-dirty");
      assert.notEqual(r.porcelain("dir/readme.md"), "", "precondition: sibling path dirty");

      // BOUNDARY: status does not auto-open and names the collision.
      const statusRes = await r.runSd(["status"]);
      const status = (JSON.parse(statusRes.stdout) as { data: StatusData }).data;
      const opened = status.files.map((f) => f.path.split("\\").join("/").toLowerCase());
      assert.ok(!opened.includes("dir/readme.md"), `status must not auto-open sibling: ${JSON.stringify(status.files)}`);
      const collisions = Array.isArray(status.caseCollisions) ? status.caseCollisions : [];
      const collision = collisions.find((c) => c.path === "dir/readme.md");
      assert.ok(collision, `status must surface caseCollisions: ${JSON.stringify(collisions)}`);
      assert.deepEqual([...collision.variants].sort(), ["dir/README.md", "dir/readme.md"]);
      assert.equal(collision.dirtyPath, "dir/readme.md");
      assert.equal(collision.hint, "sd revert dir/readme.md -f");
      assert.equal(status.summary.clean, false);

      // BOUNDARY: doctor flags read-only and never auto-resolves under fix.
      const report = await r.runSd(["doctor"]);
      const rec = caseCollisionRecord(report.stdout);
      assert.ok(rec, `doctor must flag collision: ${report.stdout}`);
      assert.equal(rec?.ok, false);
      assert.ok(rec?.hint?.includes("sd revert dir/readme.md -f"), `hint missing: ${JSON.stringify(rec)}`);
      assert.notEqual(r.porcelain("dir/readme.md"), "", "doctor must not mutate worktree");

      const fix = await r.runSd(["doctor", "fix"]);
      const fixed = caseCollisionRecord(fix.stdout);
      assert.ok(fixed, `doctor fix must still flag: ${fix.stdout}`);
      assert.equal(fixed?.ok, false);
      assert.equal(headSha(r), before, "doctor fix must not rewrite HEAD");

      // BOUNDARY: bare and bulk revert refuse; only -f rewrites HEAD.
      const bare = await r.runSd(["revert", "dir/readme.md"]);
      assert.notEqual(bare.status, 0, `bare revert must fail: ${bare.stdout}${bare.stderr}`);
      assert.equal(headSha(r), before);
      assert.equal(r.git(["status", "--porcelain"]).stdout.trim(), dirtyBefore);

      await r.runSd(["revert", "-a"]);
      assert.equal(headSha(r), before, "bulk -a must not touch committed collision");

      const res = await r.runSd(["revert", "dir/readme.md", "-f"]);
      assert.equal(res.status, 0, `revert -f must succeed: ${res.stdout}${res.stderr}`);
      assert.equal(r.git(["status", "--porcelain"]).stdout.trim(), "");
      assert.notEqual(headSha(r), before);
      const tracked = r.git(["ls-tree", "-r", "--name-only", "HEAD"]).stdout;
      assert.ok(!tracked.split(/\r?\n/).includes("dir/readme.md"), `HEAD dropped sibling: ${tracked}`);
      assert.ok(tracked.split(/\r?\n/).includes("dir/README.md"), `HEAD kept survivor: ${tracked}`);
    } finally {
      r.destroy();
    }
  });
});
