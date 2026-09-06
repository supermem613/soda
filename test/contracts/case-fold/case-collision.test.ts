import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import nodeFs from "node:fs";
import path from "node:path";

import { RealSdRepo, type RealSdResult } from "../../support/realSdRepo.js";
import { isRuntimeFunction, isRuntimeString } from "../../../src/domain/runtime-type.js";
import { readIndexPathBlobs } from "../../../src/git/indexRead.js";
import { repoWorkspaceDir } from "../../../src/workspace/paths.js";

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

function caseCollisionRecord(stdout: string): DoctorRecord | undefined {
  const data = (/* SAFETY: asserted as { data: DoctorRecord[] }. */ JSON.parse(stdout) as { data: DoctorRecord[] }).data;
  return data.find((rec) => rec.issueKind === "case-collision");
}

describe("case-fold collision: status + doctor + revert on one fixture", () => {
  it("surfaces read-only pins, refuses unsafe reverts, and resolves only with -f", async () => {
    // Checked-in case-collision seed: zero SETUP commits for the pair.
    const r = new RealSdRepo({ seed: "case-collision" });
    try {
      // Match the odsp-web artifact: the lowercase variant's bytes are on disk,
      // so the uppercase index entry is the dirty side that must be removed.
      // `BBB\n` is the checked-in seed's dir/readme.md blob.
      nodeFs.writeFileSync(path.join(r.cwd, "dir", "README.md"), "BBB\n");

      const before = r.headSha();
      // Seed is checked-in dirty on case-insensitive FS. Status/doctor pins own
      // the collision surface — no porcelain precondition spawn.

      // BOUNDARY: status does not auto-open and names the collision.
      const statusRes = await r.runSd(["status"]);
      const status = (/* SAFETY: asserted as { data: StatusData }. */ JSON.parse(statusRes.stdout) as { data: StatusData }).data;
      const opened = status.files.map((f) => f.path.split("\\").join("/").toLowerCase());
      assert.ok(!opened.includes("dir/readme.md"), `status must not auto-open sibling: ${JSON.stringify(status.files)}`);
      const collisions = Array.isArray(status.caseCollisions) ? status.caseCollisions : [];
      const collision = collisions.find((c) => c.path === "dir/readme.md");
      assert.ok(collision, `status must surface caseCollisions: ${JSON.stringify(collisions)}`);
      assert.deepEqual([...collision.variants].sort(), ["dir/README.md", "dir/readme.md"]);
      assert.equal(collision.dirtyPath, "dir/README.md");
      assert.equal(collision.hint, "sd revert dir/README.md -f");
      assert.equal(status.summary.clean, false);

      // BOUNDARY: doctor flags read-only and never auto-resolves under fix.
      const report = await r.runSd(["doctor"]);
      const rec = caseCollisionRecord(report.stdout);
      assert.ok(rec, `doctor must flag collision: ${report.stdout}`);
      assert.equal(rec?.ok, false);
      assert.equal(rec?.path, "dir/README.md");
      assert.ok(rec?.hint?.includes("sd revert dir/README.md -f"), `hint missing: ${JSON.stringify(rec)}`);
      // Doctor is read-only: HEAD pin already covers no rewrite; skip porcelain.
      const fix = await r.runSd(["doctor", "fix"]);
      const fixed = caseCollisionRecord(fix.stdout);
      assert.ok(fixed, `doctor fix must still flag: ${fix.stdout}`);
      assert.equal(fixed?.ok, false);
      assert.equal(r.headSha(), before, "doctor fix must not rewrite HEAD");

      // BOUNDARY: bare and bulk revert refuse; only -f rewrites HEAD.
      const warningChunks: string[] = [];
      const originalStderrWrite = process.stderr.write.bind(process.stderr);
      process.stderr.write = /* SAFETY: asserted as typeof process.stderr.write. */ (<TUnparsed, TUnparsed1>(chunk: string | Uint8Array, enc?: TUnparsed, cb?: TUnparsed1): boolean => {
        warningChunks.push(isRuntimeString(chunk) ? chunk : Buffer.from(chunk).toString("utf8"));
        const done = isRuntimeFunction(enc) ? enc : cb;
        if (isRuntimeFunction(done)) {
          (/* SAFETY: asserted as () => void. */ done as () => void)();
        }
        return true;
      }) as typeof process.stderr.write;
      let bare: RealSdResult;
      try {
        bare = await r.runSd(["revert", "dir/README.md"]);
      } finally {
        process.stderr.write = originalStderrWrite;
      }
      assert.notEqual(bare.status, 0, `bare revert must fail: ${bare.stdout}${bare.stderr}`);
      assert.match(
        warningChunks.join(""),
        /Resolve with: sd revert dir\/README\.md -f/,
        `auto-discovery must print the exact actionable collision path: ${warningChunks.join("")}`,
      );
      assert.equal(r.headSha(), before, "bare revert must leave HEAD and the collision");

      await r.runSd(["revert", "-a"]);
      assert.equal(r.headSha(), before, "bulk -a must not touch committed collision");

      const res = await r.runSd(["revert", "dir/README.md", "-f", "-z"]);
      assert.equal(res.status, 0, `revert -f must succeed: ${res.stdout}${res.stderr}`);
      assert.notEqual(r.headSha(), before);
      const perfDir = path.join(repoWorkspaceDir(r.cwd), "perf");
      assert.ok(nodeFs.existsSync(perfDir), perfDir);
      const perfFiles = nodeFs.readdirSync(perfDir);
      assert.equal(perfFiles.length, 1, `expected a single perf report, got ${perfFiles.join(",")}`);
      const perfReport = /* SAFETY: asserted as { phases: Array<{ name?: string }> }. */ JSON.parse(
        nodeFs.readFileSync(path.join(perfDir, perfFiles[0]), "utf8"),
      ) as { phases: Array<{ name?: string }> };
      const phaseNames = new Set(perfReport.phases.map((phase) => phase.name));
      for (const phase of [
        "revert:collision:detection",
        "revert:collision:dirty-variant",
        "revert:collision:tree-build",
        "revert:collision:commit-tree",
        "revert:collision:ref-update",
        "revert:collision:state-update",
        "revert:collision:index-resync",
      ]) {
        assert.ok(phaseNames.has(phase), `missing phase ${phase}: ${JSON.stringify(perfReport)}`);
      }
      // Survivor remains on disk. Skip porcelain and extra runSd — HEAD move is
      // the BOUNDARY proof that -f rewrote the collision away.
      assert.ok(nodeFs.existsSync(path.join(r.cwd, "dir", "README.md")), "HEAD kept survivor on disk");
      const indexEntries = readIndexPathBlobs(r.cwd);
      assert.ok(indexEntries, "live index must be readable after forced revert");
      const foldedSurvivors = indexEntries.filter((entry) => entry.path.toLowerCase() === "dir/readme.md");
      assert.deepEqual(foldedSurvivors.map((entry) => entry.path), ["dir/readme.md"]);
    } finally {
      r.destroy();
    }
  });
});
