import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import { describe, it } from "node:test";
import { createOwnershipCheckpoint, parseOwnershipTransition } from "../../src/chunks/checkpoint.js";
import { prepareOwnershipTransition } from "../../src/chunks/transition.js";
import { parsePendingV3 } from "../../src/workspace/pending.js";

const hash = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");
const before = Buffer.from("b\r\n");
const work = Buffer.from("B\n");
const beforeHash = hash(before);
const workHash = hash(work);
const checkpoint = createOwnershipCheckpoint({
  kind: "text", baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: beforeHash },
  base: before.toString("base64"), work: work.toString("base64"), archive: "journal/source.dpk",
  regions: [{ id: "A", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 }],
});
const source = {
  operationId: "revert-operation", command: "revert", args: ["-c", "A", "-a"],
  sourcePending: "1".repeat(64), stagedPending: "2".repeat(64),
  head: { sha: "a".repeat(40), ref: "refs/heads/main" }, refs: [],
};
const file = {
  path: "f.txt", depotPath: "//repo/f.txt", beforeOwners: ["A"], afterOwners: [],
  beforeCheckpoint: checkpoint, afterCheckpoint: null, workBefore: work,
};

describe("ownership transition preparation", () => {
  it("pools full checkpoint and write images once and persists a strict pending round-trip", () => {
    const prepared = prepareOwnershipTransition({ ...source, files: [{ ...file, write: { before: work, after: before } }] });
    const expected = { ...source, version: 1, files: [{
      ...file, beforeCheckpoint: { ...checkpoint, base: beforeHash, work: workHash },
      images: { [beforeHash]: before.toString("base64"), [workHash]: work.toString("base64") },
      workBefore: workHash, write: { before: workHash, after: beforeHash },
    }] };
    assert.deepEqual(prepared, expected);
    const pending = { version: 3, changelists: {}, transition: prepared };
    assert.deepEqual(parsePendingV3(JSON.parse(JSON.stringify(pending))), { ...pending, transition: expected });
  });

  it("preserves opaque null images, claims and archive evidence", () => {
    const bytes = Buffer.from([0, 0xff, 0x0a]);
    const opaque = createOwnershipCheckpoint({
      kind: "unresolved-file", baseIdentity: null, base: bytes.toString("base64"), work: null,
      claims: [{ id: "old-A", cl: "A" }, { id: "old-B", cl: "B" }], archive: "journal/opaque-source.dpk",
    });
    const prepared = prepareOwnershipTransition({ ...source, files: [{
      ...file, beforeCheckpoint: opaque, afterCheckpoint: opaque, workBefore: null,
    }] });
    assert.deepEqual(prepared.files[0], {
      ...file, beforeCheckpoint: { ...opaque, base: hash(bytes) }, afterCheckpoint: { ...opaque, base: hash(bytes) },
      images: { [hash(bytes)]: bytes.toString("base64") }, workBefore: null,
    });
    assert.deepEqual(parseOwnershipTransition(JSON.parse(JSON.stringify(prepared))), prepared);
  });

  it("keeps unchanged whole-file observations hash-only when no byte write is prepared", () => {
    const prepared = prepareOwnershipTransition({ ...source, files: [{
      ...file, beforeCheckpoint: null, afterCheckpoint: null,
    }] });
    assert.deepEqual(prepared.files[0], {
      ...file, beforeCheckpoint: null, afterCheckpoint: null, workBefore: workHash, images: {},
    });
  });
});
