import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";

import { fs, getHostFs, setHostFs, type HostFs } from "../../src/platform/hostFs.js";
import { isRuntimeFunction } from "../../src/domain/runtime-type.js";
import { reclaimUndoHygiene } from "../../src/journal/undo.js";
import { withUndoWriterLease } from "../../src/workspace/undoBarrier.js";
import {
  allExist,
  noneExist,
  seedUndoHygieneFixFixture,
} from "./doctor-undo-hygiene-fix-fixture.js";
import { TestRepo } from "./harness.js";

interface DoctorRecord {
  name: string;
  recordType?: string;
  fixStatus?: string;
  reclaimedBytes?: number;
}

test("sd doctor fix reclaims only grace-expired unreachable undo orphans", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    assert.equal((await repo.runSd(["doctor", "fix"])).status, 0);
    const fixture = seedUndoHygieneFixFixture(repo);

    const result = await repo.runSd(["doctor", "fix"]);
    const records = (/* SAFETY: asserted as { data: DoctorRecord[] }. */ JSON.parse(result.stdout) as { data: DoctorRecord[] }).data;
    const fix = records.find((record) => record.name === "undo-hygiene");

    assert.ok(fix, "no undo-hygiene fix record present");
    assert.equal(fix.recordType, "fix");
    assert.equal(fix.fixStatus, "fixed");
    assert.ok((fix.reclaimedBytes ?? 0) > 0, "reclaimed bytes are reported");
    assert.equal(
      noneExist([...fixture.oldOrphanPaths, ...fixture.tempPaths]),
      true,
      "old orphan dirs still present after fix (no destructive reclaim wired)",
    );
    assert.equal(allExist(fixture.reachablePaths), true, "reachable snapshot pairs are preserved");
    assert.equal(allExist([fixture.recentOrphanPath]), true, "in-grace orphan snapshots are preserved");
  } finally {
    repo.destroy();
  }
});

test("undo hygiene reclaim fails closed while the writer lease is held", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    assert.equal((await repo.runSd(["doctor", "fix"])).status, 0);
    const fixture = seedUndoHygieneFixFixture(repo);
    const result = withUndoWriterLease(repo.workspaceRepoDir(), () => reclaimUndoHygiene(repo.workspaceRepoDir()));

    assert.equal(result.acquired, false);
    assert.equal(result.removedObjects, 0);
    assert.equal(allExist([...fixture.oldOrphanPaths, ...fixture.tempPaths]), true);
  } finally {
    repo.destroy();
  }
});

function seedManyOrphans(snapshotRoot: string, count: number): string[] {
  const createdAt = new Date(Date.now() - 20 * 60_000).toISOString();
  const paths: string[] = [];
  for (let index = 0; index < count; index += 1) {
    const dir = path.join(snapshotRoot, `orphan-bulk-${String(index).padStart(5, "0")}`);
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(path.join(dir, "payload.txt"), `orphan-bulk-${index}`, "utf8");
    fs.writeFileSync(path.join(dir, "manifest.json"), `${JSON.stringify({ createdAt })}\n`, "utf8");
    paths.push(dir);
  }
  return paths;
}

test("undo hygiene cleanup removes every grace-expired orphan in a single pass", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    assert.equal((await repo.runSd(["doctor", "fix"])).status, 0);
    const fixture = seedUndoHygieneFixFixture(repo);
    // 256 is past common silent batch sizes (16/32/64/100) while staying cheap
    // on MemFs. Measured: 1500 bulk dirs made this case ~3.8-6.5s with no extra
    // product coverage beyond "remove every candidate in one uncapped pass".
    const bulkOrphanPaths = seedManyOrphans(fixture.snapshotRoot, 256);

    // Cleanup has no time, file, or byte budget, so one pass must remove the
    // whole grace-expired backlog no matter how large it is.
    const result = reclaimUndoHygiene(repo.workspaceRepoDir());

    assert.equal(result.acquired, true, "writer lease is acquired");
    assert.equal(
      noneExist([...bulkOrphanPaths, ...fixture.oldOrphanPaths, ...fixture.tempPaths]),
      true,
      "every grace-expired unreachable orphan is removed in a single cleanup",
    );
    assert.equal(
      allExist([fixture.recentOrphanPath, ...fixture.reachablePaths]),
      true,
      "in-grace and reachable snapshots are preserved",
    );
  } finally {
    repo.destroy();
  }
});

test("undo hygiene cleanup measures without following a link out of the snapshot tree", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  const sentinelDir = fs.mkdtempSync(path.join(os.tmpdir(), "undo-hygiene-sentinel-"));
  try {
    assert.equal((await repo.runSd(["doctor", "fix"])).status, 0);
    const fixture = seedUndoHygieneFixFixture(repo);
    const sentinelFile = path.join(sentinelDir, "keep.txt");
    fs.writeFileSync(sentinelFile, "s".repeat(100_000), "utf8");

    const createdAt = new Date(Date.now() - 20 * 60_000).toISOString();
    const orphanDir = path.join(fixture.snapshotRoot, "orphan-with-link");
    fs.mkdirSync(orphanDir, { recursive: true });
    fs.writeFileSync(path.join(orphanDir, "payload.txt"), "small", "utf8");
    fs.writeFileSync(path.join(orphanDir, "manifest.json"), `${JSON.stringify({ createdAt })}\n`, "utf8");
    // A Windows junction (a symlink on other platforms) that escapes the
    // snapshot to an external target. Cleanup must remove the orphan and never
    // traverse the link, so the measurement can neither cycle nor bill bytes
    // that live outside the tree being reclaimed.
    fs.symlinkSync(sentinelDir, path.join(orphanDir, "escape"), "junction");

    const result = reclaimUndoHygiene(repo.workspaceRepoDir());

    assert.equal(result.acquired, true, "writer lease is acquired");
    assert.equal(fs.existsSync(orphanDir), false, "orphan containing the link is removed");
    assert.equal(fs.existsSync(sentinelFile), true, "external link target survives cleanup");
    assert.ok(result.reclaimedBytes > 0, "in-tree residue is billed");
    assert.ok(
      result.reclaimedBytes < 100_000,
      "cleanup did not follow the link and bill the external target's bytes",
    );
  } finally {
    repo.destroy();
    fs.rmSync(sentinelDir, { recursive: true, force: true });
  }
});

function treeHasFiles(backend: HostFs, root: string): boolean {
  const stack = [root];
  while (stack.length > 0) {
    const current = stack.pop()!;
    let names: string[];
    try {
      names = backend.readdirSync(current);
    } catch {
      continue;
    }
    for (const name of names) {
      const absolute = path.join(current, name);
      try {
        const stat = backend.lstatSync(absolute);
        if (stat.isDirectory()) {
          stack.push(absolute);
        } else if (stat.isFile()) {
          return true;
        }
      } catch {
        continue;
      }
    }
  }
  return false;
}

test("undo hygiene reclaim deletes a nested snapshot-dir without a recursive pre-delete walk", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  const real: HostFs = getHostFs();
  try {
    assert.equal((await repo.runSd(["doctor", "fix"])).status, 0);
    const workspaceDir = repo.workspaceRepoDir();
    const snapshotRoot = path.join(workspaceDir, "journal", "undo", "snapshots");
    const createdAt = new Date(Date.now() - 20 * 60_000).toISOString();
    const orphanDir = path.join(snapshotRoot, "orphan-nested-sd");
    const nestedDir = path.join(orphanDir, ".sd", "perf");
    const payload = "nested-orphan";
    const manifest = `${JSON.stringify({ createdAt })}\n`;
    const nestedBlob = Buffer.alloc(4096, 0x5a);
    fs.mkdirSync(nestedDir, { recursive: true });
    fs.writeFileSync(path.join(orphanDir, "payload.txt"), payload, "utf8");
    fs.writeFileSync(path.join(orphanDir, "manifest.json"), manifest, "utf8");
    fs.writeFileSync(path.join(nestedDir, "trace.bin"), nestedBlob);
    const oracleBytes = Buffer.byteLength(payload, "utf8") + Buffer.byteLength(manifest, "utf8") + nestedBlob.length;

    const guarded = /* SAFETY: asserted as HostFs. */ new Proxy(/* SAFETY: asserted as HostFs. */ {} as HostFs, {
      get(_target, prop) {
        if (prop === "rmSync") {
          return (target: Parameters<HostFs["rmSync"]>[0], options?: Parameters<HostFs["rmSync"]>[1]) => {
            const absolute = String(target);
            if (options?.recursive === true && absolute === orphanDir && treeHasFiles(real, orphanDir)) {
              throw new Error("recursive rm of a populated snapshot-dir walks the tree twice");
            }
            return real.rmSync(target, options);
          };
        }
        const value = real[/* SAFETY: asserted as keyof HostFs. */ prop as keyof HostFs];
        return isRuntimeFunction(value) ? Function.prototype.bind.call(value, real) : value;
      },
    }) as HostFs;

    setHostFs(guarded);
    const result = reclaimUndoHygiene(workspaceDir);
    setHostFs(real);

    assert.equal(result.acquired, true, "writer lease is acquired");
    assert.deepEqual(result.errors, [], "reclaim must not take the recursive populated-tree path");
    assert.equal(fs.existsSync(orphanDir), false, "nested snapshot-dir is removed");
    assert.equal(result.reclaimedBytes, oracleBytes, "billed bytes match the fixture files");
  } finally {
    setHostFs(real);
    repo.destroy();
  }
});
