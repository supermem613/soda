import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import path from "node:path";
import { describe, it } from "node:test";
import { createOwnershipCheckpoint } from "../../src/chunks/checkpoint.js";
import { projectCheckpointOwnership, resolveCheckpointOwnership } from "../../src/chunks/ownership.js";
import { prepareOwnershipPublication, validateOwnershipPublicationSource } from "../../src/chunks/publish.js";
import { readArchive } from "../../src/pack/zip.js";
import { fs } from "../../src/platform/hostFs.js";
import { pendingPath } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

function fixture(repo: TestRepo) {
  const base = Buffer.from("1\n2\n3\n4\n5\n");
  const work = Buffer.from("A\n2\nBC\n5\n");
  const baseIdentity = { commit: "a".repeat(40), blob: "b".repeat(40),
    digest: createHash("sha256").update(base).digest("hex") };
  const previous = createOwnershipCheckpoint({
    kind: "text", baseIdentity, base: base.toString("base64"),
    work: Buffer.from("A\n2\nB\nC\n5\n").toString("base64"),
    regions: [
      { id: "a", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
      { id: "keep-2", kind: "keep", baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 },
      { id: "b", kind: "edit", cl: "B", baseStart: 2, baseLines: 1, workStart: 2, workLines: 1 },
      { id: "c", kind: "edit", cl: "C", baseStart: 3, baseLines: 1, workStart: 3, workLines: 1 },
      { id: "keep-5", kind: "keep", baseStart: 4, baseLines: 1, workStart: 4, workLines: 1 },
    ],
  });
  const depotPath = "//repo/f.txt";
  const ctx = { repoRoot: repo.cwd, workspaceDir: path.join(repo.cwd, ".sd"), wtName: "main", homeDir: repo.home };
  const pendingFile = pendingPath(ctx.workspaceDir, ctx.wtName);
  const pending = Buffer.from(JSON.stringify({ version: 3, changelists: {}, ownership: { [depotPath]: previous } }));
  fs.mkdirSync(path.dirname(pendingFile), { recursive: true });
  fs.writeFileSync(pendingFile, pending);
  fs.writeFileSync(path.join(repo.cwd, "f.txt"), work);
  const input = {
    path: "f.txt", depotPath, pendingRevision: createHash("sha256").update(pending).digest("hex"),
    basis: previous, baseIdentity, base, work,
  };
  return { ctx, input, pendingFile, pending, previous };
}

describe("ownership publication preparation", () => {
  it("archives the original split before sealing a current tape beside untouched B/C ambiguity", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const { ctx, input, pendingFile, pending, previous } = fixture(repo);
      const current = resolveCheckpointOwnership(input);
      const prepared = await prepareOwnershipPublication(ctx, input, {
        sourceToken: current.sourceToken, selector: { kind: "range", start: 1, end: 1 }, cl: "D",
      });
      const checkpoint = prepared.checkpoint;
      const after = resolveCheckpointOwnership({ ...input, basis: checkpoint, pendingRevision: "after" });
      assert.deepEqual(projectCheckpointOwnership(after, "D", "include"), Buffer.from("A\n2\n3\n4\n5\n"));
      assert.deepEqual(after.regions?.filter((region) => region.kind === "unresolved").flatMap((region) => region.claims),
        [{ id: "b", cl: "B" }, { id: "c", cl: "C" }]);
      const archived = await readArchive(path.join(ctx.workspaceDir, checkpoint.archive!));
      assert.deepEqual(JSON.parse(archived.get("ownership.json")!.toString("utf8")),
        { checkpoints: { [input.depotPath]: previous } });
      assert.deepEqual(fs.readFileSync(pendingFile), pending);
      assert.deepEqual(fs.readFileSync(path.join(repo.cwd, "f.txt")), input.work);
      assert.equal(prepared.sourceToken, current.sourceToken);
    } finally {
      repo.destroy();
    }
  });

  it("returns current-source guidance instead of preparing a stale region request", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const { ctx, input, pendingFile, pending } = fixture(repo);
      await assert.rejects(prepareOwnershipPublication(ctx, input, {
        sourceToken: "older-source", selector: { kind: "range", start: 1, end: 1 }, cl: "D",
      }), { code: "OWNERSHIP_CHANGED" });
      assert.deepEqual(fs.readFileSync(pendingFile), pending);
      assert.deepEqual(fs.readFileSync(path.join(repo.cwd, "f.txt")), input.work);
    } finally {
      repo.destroy();
    }
  });

  it("prepares an explicit whole-file repair and reports every replaced claim", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const { ctx, input, pendingFile, pending } = fixture(repo);
      const current = resolveCheckpointOwnership(input);
      const prepared = await prepareOwnershipPublication(ctx, input, {
        sourceToken: current.sourceToken, selector: { kind: "whole-file" }, cl: "D",
      });
      validateOwnershipPublicationSource(prepared, current);
      const after = resolveCheckpointOwnership({ ...input, basis: prepared.checkpoint, pendingRevision: "after" });
      assert.deepEqual(projectCheckpointOwnership(after, "D", "include"), input.work);
      assert.deepEqual(prepared.replacedClaims.map((claim) => claim.cl), ["A", "B", "C"]);
      assert.deepEqual(fs.readFileSync(pendingFile), pending);
    } finally {
      repo.destroy();
    }
  });

  it("refuses a prepared publication after its pending source changes", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "seed"]] });
    try {
      const { ctx, input, pendingFile, pending } = fixture(repo);
      const before = resolveCheckpointOwnership(input);
      const prepared = await prepareOwnershipPublication(ctx, input, {
        sourceToken: before.sourceToken, selector: { kind: "range", start: 1, end: 1 }, cl: "D",
      });
      const current = resolveCheckpointOwnership({ ...input, pendingRevision: "newer-pending" });
      assert.throws(() => validateOwnershipPublicationSource(prepared, current), { code: "OWNERSHIP_CHANGED" });
      assert.deepEqual(fs.readFileSync(pendingFile), pending);
    } finally {
      repo.destroy();
    }
  });
});
