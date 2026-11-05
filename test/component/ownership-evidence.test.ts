import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import path from "node:path";
import { describe, it, mock } from "node:test";
import { createOwnershipCheckpoint } from "../../src/chunks/checkpoint.js";
import { ownershipEvidenceEntries, writeOwnershipEvidence } from "../../src/chunks/evidence.js";
import { importState, writeVerifiedStateSubset } from "../../src/commands/stateArchive.js";
import { readArchive } from "../../src/pack/zip.js";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

function originalCheckpoint() {
  const base = Buffer.from("b\n");
  const checkpoint = createOwnershipCheckpoint({
    kind: "text",
    baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
    base: base.toString("base64"), work: Buffer.from("B\n").toString("base64"),
    regions: [{ id: "original-A", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 }],
  });
  if (checkpoint.kind !== "text") {
    throw new Error("fixture requires text ownership");
  }
  return checkpoint;
}

function archivedCheckpoint(archive: string) {
  const previous = originalCheckpoint();
  return createOwnershipCheckpoint({
    kind: "text", baseIdentity: previous.baseIdentity, base: previous.base, work: previous.work,
    regions: previous.regions, archive,
  });
}

function context(repo: TestRepo) {
  const workspaceDir = path.join(repo.cwd, ".sd");
  fs.mkdirSync(workspaceDir, { recursive: true });
  return { repoRoot: repo.cwd, workspaceDir, wtName: "main", homeDir: repo.home };
}

describe("original ownership evidence custody", () => {
  it("writes the exact original checkpoint into a verified state-export archive", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "b\n", "seed"]] });
    try {
      const ctx = context(repo);
      const { workspaceDir } = ctx;
      const checkpoints = { "//repo/f.txt": originalCheckpoint() };
      const before = JSON.stringify(checkpoints);
      const archive = await writeOwnershipEvidence(ctx, checkpoints);
      const entries = await readArchive(path.join(workspaceDir, archive));
      assert.deepEqual(JSON.parse(entries.get("ownership.json")!.toString("utf8")), { checkpoints });
      const manifest = JSON.parse(entries.get("manifest.json")!.toString("utf8"));
      assert.equal(manifest.kind, "soda-state-export");
      assert.equal(manifest.reason, "preserve-original-ownership-evidence");
      const bytes = fs.readFileSync(path.join(workspaceDir, archive));
      assert.equal(archive, `journal/ownership-${createHash("sha256").update(bytes).digest("hex")}.dpk`);
      assert.equal(JSON.stringify(checkpoints), before);
      assert.equal(fs.readFileSync(path.join(repo.cwd, "f.txt"), "utf8"), "b\n");
    } finally {
      repo.destroy();
    }
  });

  it("exports each transitive evidence archive once and restores the complete reference set elsewhere", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "b\n", "seed"]] });
    const restored = new TestRepo({ seed: [["f.txt", "b\n", "seed"]] });
    try {
      const ctx = context(repo);
      const first = await writeOwnershipEvidence(ctx, { "//repo/f.txt": originalCheckpoint() });
      const second = await writeOwnershipEvidence(ctx, { "//repo/f.txt": archivedCheckpoint(first) });
      const third = await writeOwnershipEvidence(ctx, {
        "//repo/f.txt": archivedCheckpoint(second), "//repo/g.txt": archivedCheckpoint(first),
      });
      const root = archivedCheckpoint(third);
      const expected = new Map([third, second, first].map((archive) => [
        `workspace/${archive}`, fs.readFileSync(path.join(ctx.workspaceDir, archive)),
      ]));
      const entries = await ownershipEvidenceEntries(ctx.workspaceDir, [root, root]);
      assert.deepEqual(entries, expected);

      const output = path.join(repo.cwd, "closed-evidence.dpk");
      await writeVerifiedStateSubset(ctx, output, entries, "test-ownership-evidence-export");
      const restoredCtx = context(restored);
      await importState(restoredCtx, output, "test-ownership-evidence-import");
      assert.deepEqual(await ownershipEvidenceEntries(restoredCtx.workspaceDir, [root]), expected);
    } finally {
      restored.destroy();
      repo.destroy();
    }
  });

  it("refuses a new evidence snapshot when prior evidence is missing", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "b\n", "seed"]] });
    try {
      const ctx = context(repo);
      await assert.rejects(writeOwnershipEvidence(ctx, {
        "//repo/f.txt": archivedCheckpoint(`journal/ownership-${"0".repeat(64)}.dpk`),
      }), { code: "OWNERSHIP_EVIDENCE_INVALID" });
      assert.equal(fs.readFileSync(path.join(repo.cwd, "f.txt"), "utf8"), "b\n");
    } finally {
      repo.destroy();
    }
  });

  it("refuses archive bytes that differ from their bound digest", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "b\n", "seed"]] });
    try {
      const ctx = context(repo);
      const archive = await writeOwnershipEvidence(ctx, { "//repo/f.txt": originalCheckpoint() });
      fs.writeFileSync(path.join(ctx.workspaceDir, archive), "changed archive bytes");
      await assert.rejects(ownershipEvidenceEntries(ctx.workspaceDir, [archivedCheckpoint(archive)]),
        { code: "OWNERSHIP_EVIDENCE_INVALID" });
    } finally {
      repo.destroy();
    }
  });

  it("refuses a journal directory that resolves outside the workspace", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "b\n", "seed"]] });
    try {
      const ctx = context(repo);
      const outside = path.join(repo.home, "outside-journal");
      fs.mkdirSync(outside, { recursive: true });
      fs.symlinkSync(outside, path.join(ctx.workspaceDir, "journal"), "junction");
      await assert.rejects(writeOwnershipEvidence(ctx, { "//repo/f.txt": originalCheckpoint() }),
        { code: "OWNERSHIP_EVIDENCE_INVALID" });
    } finally {
      repo.destroy();
    }
  });

  it("exports the same captured bytes that it validates and decodes", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "b\n", "seed"]] });
    try {
      const ctx = context(repo);
      const archive = await writeOwnershipEvidence(ctx, { "//repo/f.txt": originalCheckpoint() });
      const source = path.join(ctx.workspaceDir, archive);
      const expected = fs.readFileSync(source);
      const read = getHostFs().readFileSync.bind(getHostFs());
      const hook = mock.method(getHostFs(), "readFileSync", (...args: Parameters<typeof fs.readFileSync>) => {
        const bytes = read(...args);
        if (args[0] === source) {
          fs.writeFileSync(source, "replaced after the snapshot read");
        }
        return bytes;
      });
      try {
        const entries = await ownershipEvidenceEntries(ctx.workspaceDir, [archivedCheckpoint(archive)]);
        assert.deepEqual(entries.get(`workspace/${archive}`), expected);
      } finally {
        hook.mock.restore();
      }
    } finally {
      repo.destroy();
    }
  });
});
