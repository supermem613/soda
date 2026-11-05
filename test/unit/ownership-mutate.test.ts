import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import { describe, it } from "node:test";
import { createOwnershipCheckpoint, type OwnershipCheckpoint } from "../../src/chunks/checkpoint.js";
import { prepareOwnershipAssignment, type PreparedOwnershipAssignment } from "../../src/chunks/mutate.js";
import { ownershipRegionRef, projectCheckpointOwnership, resolveCheckpointOwnership } from "../../src/chunks/ownership.js";

const base = Buffer.from("1\n2\n3\n4\n5\n6\n7\n");
const work = Buffer.from("1\nB\n3\nD\n5\nF\n7\n");

function read(basis: OwnershipCheckpoint | { kind: "whole-file"; cl: string } = { kind: "whole-file", cl: "A" }) {
  return resolveCheckpointOwnership({
    path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1", basis,
    baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
    base, work,
  });
}

function checkpointOf(prepared: PreparedOwnershipAssignment) {
  if (prepared.status !== "resolved") {
    throw new Error("fixture requires a resolved assignment");
  }
  return prepared.checkpoint;
}

function boundedUnknown() {
  const base = Buffer.from("1\n2\n3\n4\n5\n");
  const priorWork = Buffer.from("A\n2\nB\nC\n5\n");
  const work = Buffer.from("A\n2\nBC\n5\n");
  const baseIdentity = { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") };
  const previous = createOwnershipCheckpoint({
    kind: "text", baseIdentity, base: base.toString("base64"), work: priorWork.toString("base64"),
    archive: "journal/ownership-source.dpk",
    regions: [
      { id: "a", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
      { id: "keep-2", kind: "keep", baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 },
      { id: "b", kind: "edit", cl: "B", baseStart: 2, baseLines: 1, workStart: 2, workLines: 1 },
      { id: "c", kind: "edit", cl: "C", baseStart: 3, baseLines: 1, workStart: 3, workLines: 1 },
      { id: "keep-5", kind: "keep", baseStart: 4, baseLines: 1, workStart: 4, workLines: 1 },
    ],
  });
  return { previous, result: resolveCheckpointOwnership({
    path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1",
    basis: previous, baseIdentity, base, work,
  }) };
}

describe("ownership assignment preparation", () => {
  it("moves and unassigns the middle whole-file edit while preserving both outside owners", () => {
    const before = read();
    const saved = JSON.stringify(before);
    const moved = prepareOwnershipAssignment(before, {
      sourceToken: before.sourceToken, selector: { kind: "range", start: 4, end: 4 }, cl: "B",
    });
    const afterMove = read(checkpointOf(moved));
    assert.deepEqual(projectCheckpointOwnership(afterMove, "A", "include"), Buffer.from("1\nB\n3\n4\n5\nF\n7\n"));
    assert.deepEqual(projectCheckpointOwnership(afterMove, "B", "include"), Buffer.from("1\n2\n3\nD\n5\n6\n7\n"));
    const unassigned = prepareOwnershipAssignment(afterMove, {
      sourceToken: afterMove.sourceToken, selector: { kind: "range", start: 4, end: 4 }, cl: "default",
    });
    const afterUnassign = read(checkpointOf(unassigned));
    assert.deepEqual(projectCheckpointOwnership(afterUnassign, "A", "include"), Buffer.from("1\nB\n3\n4\n5\nF\n7\n"));
    assert.deepEqual(projectCheckpointOwnership(afterUnassign, "default", "include"), Buffer.from("1\n2\n3\nD\n5\n6\n7\n"));
    assert.equal(JSON.stringify(before), saved);
    assert.deepEqual(Buffer.from(checkpointOf(unassigned).work, "base64"), work);
  });

  it("refuses a range assignment from an older source token", () => {
    const before = read();
    assert.throws(() => prepareOwnershipAssignment(before, {
      sourceToken: "older-source", selector: { kind: "range", start: 4, end: 4 }, cl: "B",
    }), { name: "SodaError", code: "OWNERSHIP_CHANGED", exitCode: 1 });
  });

  it("reports an unchanged range instead of preparing a checkpoint write", () => {
    const before = read();
    assert.throws(() => prepareOwnershipAssignment(before, {
      sourceToken: before.sourceToken, selector: { kind: "range", start: 1, end: 1 }, cl: "B",
    }), { name: "SodaError", message: "soda: no changed lines in shared.txt within 1-1." });
  });

  it("retains the original evidence when assigning A beside an untouched B/C ambiguity", () => {
    const { previous, result: before } = boundedUnknown();
    const saved = JSON.stringify(before);
    const prepared = prepareOwnershipAssignment(before, {
      sourceToken: before.sourceToken, selector: { kind: "range", start: 1, end: 1 }, cl: "D",
    });
    assert.equal(prepared.status, "requires-evidence");
    if (prepared.status !== "requires-evidence") {
      throw new Error("publication must first retain prior evidence");
    }
    assert.deepEqual(prepared.previous, previous);
    assert.equal(prepared.work, Buffer.from("A\n2\nBC\n5\n").toString("base64"));
    assert.deepEqual(prepared.regions.filter((region) => region.kind !== "keep").map((region) =>
      region.kind === "edit" ? region.cl : region.claims.map((claim) => claim.cl)),
    ["D", ["B", "C"]]);
    assert.deepEqual(prepared.replacedClaims.map((claim) => claim.cl), ["A"]);
    assert.equal(JSON.stringify(before), saved);
  });

  it("explicitly repairs the complete B/C component and reports all replaced claims", () => {
    const { result: before } = boundedUnknown();
    const component = before.regions?.find((region) => region.kind === "unresolved");
    if (!component) {
      throw new Error("fixture requires bounded ambiguity");
    }
    for (const cl of ["D", "default"]) {
      const prepared = prepareOwnershipAssignment(before, {
        sourceToken: before.sourceToken, selector: { kind: "region", ref: ownershipRegionRef(before, component) }, cl,
      });
      const checkpoint = checkpointOf(prepared);
      const after = resolveCheckpointOwnership({
        path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-2", basis: checkpoint,
        baseIdentity: checkpoint.baseIdentity, base: Buffer.from(checkpoint.base, "base64"), work: Buffer.from(checkpoint.work, "base64"),
      });
      assert.deepEqual(projectCheckpointOwnership(after, cl, "include"), Buffer.from("1\n2\nBC\n5\n"));
      assert.deepEqual(projectCheckpointOwnership(after, "A", "include"), Buffer.from("A\n2\n3\n4\n5\n"));
      assert.deepEqual(prepared.replacedClaims, [{ id: "b", cl: "B" }, { id: "c", cl: "C" }]);
    }
  });

  it("returns the exact whole-component command when a requested range is partial", () => {
    const { previous } = boundedUnknown();
    if (previous.kind !== "text") {
      throw new Error("fixture requires a text checkpoint");
    }
    const checkpoint = createOwnershipCheckpoint({
      kind: "text", baseIdentity: previous.baseIdentity, base: previous.base, work: previous.work,
      regions: [previous.regions[0], previous.regions[1], {
        id: "bc", kind: "unresolved", claims: [{ id: "b", cl: "B" }, { id: "c", cl: "C" }],
        baseStart: 2, baseLines: 2, workStart: 2, workLines: 2,
      }, previous.regions[4]],
    });
    const before = resolveCheckpointOwnership({
      path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1", basis: checkpoint,
      baseIdentity: previous.baseIdentity, base: Buffer.from(previous.base, "base64"), work: Buffer.from(previous.work, "base64"),
    });
    const component = before.regions?.find((region) => region.kind === "unresolved");
    if (!component || component.kind !== "unresolved") {
      throw new Error("fixture requires bounded ambiguity");
    }
    const fullSelection = `shared.txt:@${ownershipRegionRef(before, component)}`;
    for (const cl of ["D", "default"]) {
      assert.throws(() => prepareOwnershipAssignment(before, {
        sourceToken: before.sourceToken, selector: { kind: "range", start: 3, end: 3 }, cl,
      }), { name: "SodaError", code: "OWNERSHIP_UNRESOLVED", hint: /replaces the listed prior claims/,
        detail: { code: "OWNERSHIP_UNRESOLVED", path: "shared.txt", sourceToken: before.sourceToken,
          regionId: component.id, claims: component.claims, fullSelection,
          repair: { command: "chunk", args: cl === "default" ? ["-d", fullSelection] : ["-c", cl, fullSelection] } } });
    }
  });

  it("takes all current text edits through explicit whole-file assignment", () => {
    const { result: before } = boundedUnknown();
    const prepared = prepareOwnershipAssignment(before, {
      sourceToken: before.sourceToken, selector: { kind: "whole-file" }, cl: "D",
    });
    const checkpoint = checkpointOf(prepared);
    const after = resolveCheckpointOwnership({
      path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-2", basis: checkpoint,
      baseIdentity: checkpoint.baseIdentity, base: Buffer.from(checkpoint.base, "base64"), work: Buffer.from(checkpoint.work, "base64"),
    });
    assert.deepEqual(projectCheckpointOwnership(after, "D", "include"), Buffer.from("A\n2\nBC\n5\n"));
    assert.deepEqual(prepared.replacedClaims.map((claim) => claim.cl), ["A", "B", "C"]);
  });

  it("repairs an unknown file extent using actual text images rather than old anchors", () => {
    const previous = createOwnershipCheckpoint({
      kind: "unresolved-file", baseIdentity: null, base: null, work: null,
      claims: [{ id: "a", cl: "A" }, { id: "b", cl: "B" }], archive: "recovery/operation.dpk",
    });
    const before = read(previous);
    const prepared = prepareOwnershipAssignment(before, {
      sourceToken: before.sourceToken, selector: { kind: "whole-file" }, cl: "D",
    });
    assert.deepEqual(projectCheckpointOwnership(read(checkpointOf(prepared)), "D", "include"), work);
    assert.deepEqual(prepared.replacedClaims, [{ id: "a", cl: "A" }, { id: "b", cl: "B" }]);
  });

  it("unassigns only the referenced duplicate edit and preserves the sibling contribution", () => {
    const base = Buffer.from("s\nb\nx\nb\ny\n");
    const work = Buffer.from("s\nB\nx\nB\ny\n");
    const input = {
      path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1",
      baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
      base, work,
    };
    const before = resolveCheckpointOwnership({ ...input, basis: { kind: "whole-file", cl: "A" } });
    const first = before.regions?.find((region) => region.kind === "edit")!;
    const moved = prepareOwnershipAssignment(before, {
      sourceToken: before.sourceToken, selector: { kind: "region", ref: ownershipRegionRef(before, first) }, cl: "B",
    });
    const afterMove = resolveCheckpointOwnership({ ...input, basis: checkpointOf(moved) });
    const assignedFirst = afterMove.regions?.find((region) => region.kind === "edit" && region.cl === "B")!;
    const unassigned = prepareOwnershipAssignment(afterMove, {
      sourceToken: afterMove.sourceToken, selector: { kind: "region", ref: ownershipRegionRef(afterMove, assignedFirst) }, cl: "default",
    });
    const after = resolveCheckpointOwnership({ ...input, basis: checkpointOf(unassigned) });
    assert.deepEqual(projectCheckpointOwnership(after, "A", "include"), Buffer.from("s\nb\nx\nB\ny\n"));
    assert.deepEqual(projectCheckpointOwnership(after, "default", "include"), Buffer.from("s\nB\nx\nb\ny\n"));
  });

  it("unassigns the exact shared or EOF deletion without taking the sibling replacement", () => {
    const base = Buffer.from("a\nb\n");
    const baseIdentity = { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") };
    for (const deletionFirst of [true, false]) {
      const previous = createOwnershipCheckpoint({
        kind: "text", baseIdentity, base: base.toString("base64"), work: Buffer.from("B\n").toString("base64"),
        regions: deletionFirst ? [
          { id: "deleted", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 0 },
          { id: "replaced", kind: "edit", cl: "B", baseStart: 1, baseLines: 1, workStart: 0, workLines: 1 },
        ] : [
          { id: "replaced", kind: "edit", cl: "B", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
          { id: "deleted", kind: "edit", cl: "A", baseStart: 1, baseLines: 1, workStart: 1, workLines: 0 },
        ],
      });
      const input = { path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1",
        baseIdentity, base, work: Buffer.from("C\n") };
      const before = resolveCheckpointOwnership({ ...input, basis: previous });
      const deleted = before.regions?.find((region) => region.kind === "edit" && region.cl === "A")!;
      const prepared = prepareOwnershipAssignment(before, {
        sourceToken: before.sourceToken, selector: { kind: "region", ref: ownershipRegionRef(before, deleted) }, cl: "default",
      });
      const after = resolveCheckpointOwnership({ ...input, basis: checkpointOf(prepared) });
      assert.deepEqual(projectCheckpointOwnership(after, "B", "include"), Buffer.from(deletionFirst ? "a\nC\n" : "C\nb\n"));
      assert.deepEqual(projectCheckpointOwnership(after, "default", "include"), Buffer.from(deletionFirst ? "b\n" : "a\n"));
    }
  });
});
