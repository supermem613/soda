import { strict as assert } from "node:assert";
import path from "node:path";
import { describe, it } from "node:test";
import { createOwnershipCheckpoint } from "../../src/chunks/checkpoint.js";
import { ownershipStateEvidenceEntries, writeOwnershipEvidence } from "../../src/chunks/evidence.js";
import { importState } from "../../src/commands/stateArchive.js";
import { fs } from "../../src/platform/hostFs.js";
import { writeArchive } from "../../src/pack/zip.js";
import { TestRepo } from "./harness.js";

async function fixture(repo: TestRepo) {
  const ctx = { repoRoot: repo.cwd, workspaceDir: path.join(repo.cwd, ".sd"), wtName: "main", homeDir: repo.home };
  const data = {
    kind: "unresolved-file", baseIdentity: null, base: null, work: null, claims: [{ id: "original", cl: "A" }],
  };
  const original = createOwnershipCheckpoint(data);
  const first = await writeOwnershipEvidence(ctx, { "//repo/f.txt": original });
  const secondCheckpoint = createOwnershipCheckpoint({ ...data, archive: first });
  const second = await writeOwnershipEvidence(ctx, { "//repo/f.txt": secondCheckpoint });
  const current = createOwnershipCheckpoint({ ...data, archive: second });
  const pending = Buffer.from(JSON.stringify({ version: 3, changelists: {}, ownership: { "//repo/f.txt": current } }));
  return { ctx, first, second, current, pending };
}

describe("ownership state archive custody", () => {
  it("collects evidence retained only by carry custody after live pending pruning", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "original\n", "seed"]] });
    try {
      const { ctx, first, second, pending } = await fixture(repo);
      const carry = Buffer.from(JSON.stringify({ version: 2, files: [], pending: JSON.parse(pending.toString("utf8")) }));
      const entries = await ownershipStateEvidenceEntries(ctx.workspaceDir, [carry]);
      assert.deepEqual([...entries.keys()].sort(), [`workspace/${first}`, `workspace/${second}`].sort());
    } finally {
      repo.destroy();
    }
  });

  it("collects the complete flat evidence set referenced by a pending snapshot", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "original\n", "seed"]] });
    try {
      const { ctx, first, second, pending } = await fixture(repo);
      const entries = await ownershipStateEvidenceEntries(ctx.workspaceDir, [pending]);
      assert.deepEqual([...entries.keys()].sort(), [`workspace/${first}`, `workspace/${second}`].sort());
      assert.deepEqual(entries.get(`workspace/${first}`), fs.readFileSync(path.join(ctx.workspaceDir, first)));
      assert.deepEqual(entries.get(`workspace/${second}`), fs.readFileSync(path.join(ctx.workspaceDir, second)));
    } finally {
      repo.destroy();
    }
  });

  it("collects evidence referenced only by a pooled transition frame", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "original\n", "seed"]] });
    try {
      const { ctx, first, second, current } = await fixture(repo);
      const transition = {
        version: 1,
        operationId: "operation",
        command: "sd",
        args: [],
        sourcePending: "a".repeat(64),
        stagedPending: "b".repeat(64),
        head: { sha: null, ref: null },
        refs: [],
        files: [{
          path: "f.txt",
          depotPath: "//repo/f.txt",
          images: {},
          beforeCheckpoint: current,
          afterCheckpoint: null,
          beforeOwners: ["A"],
          afterOwners: [],
          workBefore: null,
        }],
      };
      const pending = Buffer.from(JSON.stringify({ transition }));
      const entries = await ownershipStateEvidenceEntries(ctx.workspaceDir, [pending]);
      assert.deepEqual([...entries.keys()].sort(), [`workspace/${first}`, `workspace/${second}`].sort());
    } finally {
      repo.destroy();
    }
  });

  it("refuses an imported open evidence graph before replacing existing work", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "original\n", "seed"]] });
    try {
      const { ctx, second, pending } = await fixture(repo);
      const archive = path.join(repo.cwd, "incomplete.dpk");
      await writeArchive(archive, [
        { name: "manifest.json", data: Buffer.from(JSON.stringify({ kind: "soda-state-export", version: 1 })) },
        { name: "workspace/worktrees/main/pending.json", data: pending },
        { name: `workspace/${second}`, data: fs.readFileSync(path.join(ctx.workspaceDir, second)) },
        { name: "worktree/f.txt", data: Buffer.from("would replace original\n") },
      ]);
      await assert.rejects(importState(ctx, archive, "import-state"), { code: "OWNERSHIP_EVIDENCE_INVALID" });
      assert.equal(fs.readFileSync(path.join(repo.cwd, "f.txt"), "utf8"), "original\n");
    } finally {
      repo.destroy();
    }
  });
});
