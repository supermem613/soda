import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import { describe, it } from "node:test";
import { createOwnershipCheckpoint, type OwnershipBaseIdentity, type OwnershipRegion, type TextOwnershipCheckpoint } from "../../src/chunks/checkpoint.js";
import { prepareOwnershipConsumption } from "../../src/chunks/consume.js";
import { resolveCheckpointOwnership } from "../../src/chunks/ownership.js";

function identity(bytes: Buffer): OwnershipBaseIdentity {
  return { commit: "a".repeat(40),
    blob: createHash("sha1").update(`blob ${bytes.length}\0`).update(bytes).digest("hex"),
    digest: createHash("sha256").update(bytes).digest("hex") };
}

function fixture(base: string, work: string, regions: OwnershipRegion[]) {
  const before = Buffer.from(base);
  const after = Buffer.from(work);
  const checkpoint = createOwnershipCheckpoint({ kind: "text", baseIdentity: identity(before),
    base: before.toString("base64"), work: after.toString("base64"), regions });
  const resolution = resolveCheckpointOwnership({
    path: "f.txt", depotPath: "//f.txt", pendingRevision: "pending", basis: checkpoint,
    baseIdentity: identity(before), base: before, work: after,
  });
  return { checkpoint, resolution };
}

function owners(checkpoint: TextOwnershipCheckpoint | null) {
  return checkpoint?.regions.flatMap((region) => region.kind === "edit" ? [[region.id, region.cl]] : []) ?? [];
}

const tape: OwnershipRegion[] = [
  { id: "k1", kind: "keep", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
  { id: "a", kind: "edit", cl: "A", baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 },
  { id: "k3", kind: "keep", baseStart: 2, baseLines: 1, workStart: 2, workLines: 1 },
  { id: "b", kind: "edit", cl: "B", baseStart: 3, baseLines: 1, workStart: 3, workLines: 1 },
  { id: "k5", kind: "keep", baseStart: 4, baseLines: 1, workStart: 4, workLines: 1 },
  { id: "default", kind: "edit", cl: "default", baseStart: 5, baseLines: 1, workStart: 5, workLines: 1 },
  { id: "k7", kind: "keep", baseStart: 6, baseLines: 1, workStart: 6, workLines: 1 },
];

describe("prepared ownership consumption", () => {
  it("submits only A and records B/default against the exact new base", () => {
    const { resolution } = fixture("1\n2\n3\n4\n5\n6\n7\n", "1\nB\n3\nD\n5\nF\n7\n", tape);
    const expectedBase = Buffer.from("1\nB\n3\n4\n5\n6\n7\n");
    const result = prepareOwnershipConsumption(resolution, "A", "submit", identity(expectedBase));
    assert.deepEqual([result.base.toString(), result.work.toString(), owners(result.afterCheckpoint)],
      [expectedBase.toString(), "1\nB\n3\nD\n5\nF\n7\n", [["b", "B"], ["default", "default"]]]);
  });

  it("reverts only A and keeps exact sibling identities", () => {
    const { resolution } = fixture("1\n2\n3\n4\n5\n6\n7\n", "1\nB\n3\nD\n5\nF\n7\n", tape);
    const result = prepareOwnershipConsumption(resolution, "A", "revert");
    assert.deepEqual([result.work.toString(), owners(result.afterCheckpoint)],
      ["1\n2\n3\nD\n5\nF\n7\n", [["b", "B"], ["default", "default"]]]);
  });

  for (const mode of ["submit", "revert"] as const) {
    it(`preserves the sibling deletion at a coincident anchor during ${mode}`, () => {
      const { resolution } = fixture("a\nb\nc\nd\n", "a\nd\n", [
        { id: "ka", kind: "keep", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
        { id: "delete-b", kind: "edit", cl: "A", baseStart: 1, baseLines: 1, workStart: 1, workLines: 0 },
        { id: "delete-c", kind: "edit", cl: "B", baseStart: 2, baseLines: 1, workStart: 1, workLines: 0 },
        { id: "kd", kind: "keep", baseStart: 3, baseLines: 1, workStart: 1, workLines: 1 },
      ]);
      const base = mode === "submit" ? "a\nc\nd\n" : "a\nb\nc\nd\n";
      const work = mode === "submit" ? "a\nd\n" : "a\nb\nd\n";
      const result = prepareOwnershipConsumption(resolution, "A", mode, identity(Buffer.from(base)));
      assert.deepEqual([result.base.toString(), result.work.toString(), owners(result.afterCheckpoint)],
        [base, work, [["delete-c", "B"]]]);
    });
  }

  it("preserves an excluded bounded ambiguity and requests original evidence custody", () => {
    const { checkpoint, resolution } = fixture("a\nb\nc\nd\ne\n", "a\nB\nc\nD\ne\n", [
      { id: "ka", kind: "keep", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
      { id: "bc", kind: "unresolved", claims: [{ id: "old-b", cl: "B" }, { id: "old-c", cl: "C" }],
        baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 },
      { id: "kc", kind: "keep", baseStart: 2, baseLines: 1, workStart: 2, workLines: 1 },
      { id: "d", kind: "edit", cl: "D", baseStart: 3, baseLines: 1, workStart: 3, workLines: 1 },
      { id: "ke", kind: "keep", baseStart: 4, baseLines: 1, workStart: 4, workLines: 1 },
    ]);
    const result = prepareOwnershipConsumption(resolution, "D", "revert");
    assert.deepEqual([result.work.toString(), result.originalEvidence, result.afterCheckpoint?.regions
      .filter((region) => region.kind === "unresolved").map((region) => region.claims)],
    ["a\nB\nc\nd\ne\n", checkpoint, [[{ id: "old-b", cl: "B" }, { id: "old-c", cl: "C" }]]]);
  });

  it("refuses consumption of a candidate owner instead of selecting its ambiguous bytes", () => {
    const { resolution } = fixture("b\n", "B\n", [
      { id: "bc", kind: "unresolved", claims: [{ id: "b", cl: "B" }, { id: "c", cl: "C" }],
        baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
    ]);
    assert.throws(() => prepareOwnershipConsumption(resolution, "B", "revert"),
      { code: "OWNERSHIP_UNRESOLVED" });
  });
});
