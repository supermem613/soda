import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import { describe, it } from "node:test";
import { createOwnershipCheckpoint, parseOwnershipCheckpoint, parseOwnershipTransition } from "../../src/chunks/checkpoint.js";
import { resolveWorkOwnership, transportBaseOwnership } from "../../src/chunks/lineage.js";

function seal<TData extends object>(data: TData) {
  // The key list is an independent canonical-JSON oracle for this schema.
  const keys = [
    "archive", "base", "baseIdentity", "baseLines", "baseStart", "blob", "claims", "cl", "commit",
    "digest", "id", "kind", "regions", "work", "workLines", "workStart",
  ].sort();
  return { ...data, revision: createHash("sha256").update(JSON.stringify(data, keys)).digest("hex") };
}

function baseIdentity(bytes: string) {
  return {
    commit: "a".repeat(40),
    blob: "b".repeat(40),
    digest: createHash("sha256").update(Buffer.from(bytes, "base64")).digest("hex"),
  };
}

describe("ownership checkpoint codec", () => {
  it("round-trips an exact-byte region tape with an ordered EOF deletion", () => {
    const base = Buffer.from("a\r\nb\nc").toString("base64");
    const checkpoint = seal({
      kind: "text",
      baseIdentity: baseIdentity(base),
      base,
      work: Buffer.from("a\r\nB\n").toString("base64"),
      regions: [
        { id: "keep", kind: "keep", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
        { id: "owner-a", kind: "edit", cl: "A", baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 },
        { id: "owner-b", kind: "edit", cl: "B", baseStart: 2, baseLines: 1, workStart: 2, workLines: 0 },
      ],
    });

    assert.deepEqual(parseOwnershipCheckpoint(JSON.parse(JSON.stringify(checkpoint))), checkpoint);
  });

  it("creates a deterministic checkpoint revision from exact images and ownership", () => {
    const base = Buffer.from("b\n").toString("base64");
    const data = {
      kind: "text",
      baseIdentity: baseIdentity(base),
      base,
      work: "",
      regions: [{ id: "deleted", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 0 }],
    };
    assert.deepEqual(createOwnershipCheckpoint(data), seal(data));
  });

  it("preserves opaque recovery images, claims and the verified archive reference", () => {
    const checkpoint = seal({
      kind: "unresolved-file",
      baseIdentity: null,
      base: Buffer.from([0, 0xff, 0x0a]).toString("base64"),
      work: null,
      claims: [{ id: "prior-a", cl: "A" }, { id: "prior-b", cl: "B" }],
      archive: "recovery/operation.dpk",
    });
    assert.deepEqual(parseOwnershipCheckpoint(checkpoint), checkpoint);
  });

  it("binds prior archived evidence to a bounded unresolved text checkpoint", () => {
    const base = Buffer.from("a\nb\n").toString("base64");
    const checkpoint = seal({
      kind: "text", baseIdentity: baseIdentity(base), base, work: Buffer.from("a\nBC\n").toString("base64"),
      archive: "journal/ownership-source.dpk",
      regions: [
        { id: "keep", kind: "keep", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
        { id: "bc", kind: "unresolved", claims: [{ id: "b", cl: "B" }, { id: "c", cl: "C" }],
          baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 },
      ],
    });
    assert.deepEqual(parseOwnershipCheckpoint(checkpoint), checkpoint);
  });

  it("preserves archived evidence during a pure work observation", () => {
    const base = Buffer.from("b\n").toString("base64");
    const checkpoint = createOwnershipCheckpoint({
      kind: "text", baseIdentity: baseIdentity(base), base, work: Buffer.from("B\n").toString("base64"),
      archive: "journal/ownership-source.dpk",
      regions: [{ id: "a", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 }],
    });
    if (checkpoint.kind !== "text") {
      throw new Error("fixture requires a text checkpoint");
    }
    const observed = resolveWorkOwnership(checkpoint, Buffer.from("C\n"));
    assert.deepEqual({ status: observed.status, archive: observed.status === "resolved" ? observed.nextCheckpoint.archive : null },
      { status: "resolved", archive: "journal/ownership-source.dpk" });
  });

  for (const prefix of ["", "prefix\n"]) {
    it(`preserves archived evidence during base transport with ${JSON.stringify(prefix)} prefix`, () => {
      const base = Buffer.from("b\n").toString("base64");
      const checkpoint = createOwnershipCheckpoint({
        kind: "text", baseIdentity: baseIdentity(base), base, work: Buffer.from("B\n").toString("base64"),
        archive: "journal/ownership-source.dpk",
        regions: [{ id: "a", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 }],
      });
      if (checkpoint.kind !== "text") {
        throw new Error("fixture requires a text checkpoint");
      }
      const current = Buffer.from(`${prefix}b\n`);
      const identity = { ...baseIdentity(current.toString("base64")), commit: "c".repeat(40) };
      const observed = transportBaseOwnership(checkpoint, identity, current);
      assert.deepEqual({ status: observed.status, archive: observed.status === "transported" ? observed.checkpoint.archive : null },
        { status: "transported", archive: "journal/ownership-source.dpk" });
    });
  }

  for (const archive of ["../outside.dpk", "..\\outside.dpk", "C:\\outside.dpk", "/outside.dpk", "C:outside.dpk", "bad\0.dpk"]) {
    it(`refuses an unsafe ownership archive reference ${JSON.stringify(archive)}`, () => {
      const checkpoint = seal({
        kind: "unresolved-file", baseIdentity: null, base: null, work: null,
        claims: [{ id: "a", cl: "A" }], archive,
      });
      assert.throws(() => parseOwnershipCheckpoint(checkpoint), {
        name: "SodaError", code: "OWNERSHIP_STATE_INVALID", exitCode: 1,
      });
    });
  }

  const base = Buffer.from("a\nb\n").toString("base64");
  const work = Buffer.from("a\nB\n").toString("base64");
  const keep = { id: "keep", kind: "keep", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 };
  const edit = { id: "edit", kind: "edit", cl: "A", baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 };
  for (const [label, invalid] of [
    ["unknown region variant", { kind: "text", base, work, regions: [keep, { ...edit, kind: "future" }] }],
    ["mixed legacy authority", { kind: "text", base, work, regions: [keep, edit], chunkOwnership: {} }],
    ["non-canonical image", { kind: "text", base, work: `${work}!`, regions: [keep, edit] }],
    ["fractional span", { kind: "text", base, work, regions: [keep, { ...edit, baseLines: 0.5 }] }],
    ["gap", { kind: "text", base, work, regions: [{ ...keep, baseLines: 0 }, edit] }],
    ["overlap", { kind: "text", base, work, regions: [keep, { ...edit, workStart: 0 }] }],
    ["incomplete partition", { kind: "text", base, work, regions: [keep] }],
    ["false keep", { kind: "text", base, work, regions: [keep, { ...edit, kind: "keep", cl: undefined }] }],
    ["duplicate identity", { kind: "text", base, work, regions: [keep, { ...edit, id: "keep" }] }],
    ["unbounded ambiguity", { kind: "text", base, work, regions: [keep, { ...edit, kind: "unresolved", cl: undefined, claims: [] }] }],
  ] as const) {
    it(`returns a typed repair diagnostic for ${label}`, () => {
      assert.throws(() => parseOwnershipCheckpoint(seal({ ...invalid, baseIdentity: baseIdentity(base) }), "pending.json"), {
        name: "SodaError",
        code: "OWNERSHIP_STATE_INVALID",
        hint: "Run sd doctor. Restore the verified pending-state archive before retrying.",
      });
    });
  }

  it("verifies the checkout-form digest separately from Git object identity", () => {
    const checkpoint = seal({
      kind: "text", baseIdentity: { ...baseIdentity(base), digest: "0".repeat(64) }, base, work, regions: [keep, edit],
    });
    assert.throws(() => parseOwnershipCheckpoint(checkpoint), {
      code: "OWNERSHIP_STATE_INVALID",
      detail: {
        code: "OWNERSHIP_STATE_INVALID", store: "ownership checkpoint",
        issues: ["checkout-form base digest does not match its image"],
      },
    });
  });

  it("verifies the complete checkpoint revision before accepting the region tape", () => {
    const checkpoint = seal({ kind: "text", baseIdentity: baseIdentity(base), base, work, regions: [keep, edit] });
    assert.throws(() => parseOwnershipCheckpoint({ ...checkpoint, work: base }), {
      code: "OWNERSHIP_STATE_INVALID",
      detail: {
        code: "OWNERSHIP_STATE_INVALID", store: "ownership checkpoint",
        issues: ["checkpoint revision does not match its contents"],
      },
    });
  });
});

describe("ownership transition codec", () => {
  const before = Buffer.from("b\n");
  const work = Buffer.from("B\n");
  const beforeDigest = createHash("sha256").update(before).digest("hex");
  const workDigest = createHash("sha256").update(work).digest("hex");
  const checkpoint = seal({
    kind: "text",
    baseIdentity: baseIdentity(before.toString("base64")),
    base: before.toString("base64"),
    work: work.toString("base64"),
    regions: [{ id: "A", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 }],
  });
  const file = {
    path: "a.txt",
    depotPath: "//depot/a.txt",
    images: { [beforeDigest]: before.toString("base64"), [workDigest]: work.toString("base64") },
    beforeCheckpoint: { ...checkpoint, base: beforeDigest, work: workDigest },
    afterCheckpoint: null,
    beforeOwners: ["A"],
    afterOwners: [],
    workBefore: workDigest,
    write: { before: workDigest, after: beforeDigest },
  };
  const transition = {
    version: 1,
    operationId: "operation-1",
    command: "revert",
    args: ["-a", "-c", "A"],
    sourcePending: "1".repeat(64),
    stagedPending: "2".repeat(64),
    head: { sha: "a".repeat(40), ref: "refs/heads/main" },
    refs: [],
    files: [file],
  };

  it("round-trips an exact revert with one copy of each file image", () => {
    assert.deepEqual(parseOwnershipTransition(JSON.parse(JSON.stringify(transition))), transition);
  });

  it("retains archived evidence when decoding checkpoint images from a transition pool", () => {
    const archived = seal({ ...checkpoint, archive: "journal/ownership-source.dpk" });
    const prepared = { ...transition, files: [{ ...file,
      beforeCheckpoint: { ...archived, base: beforeDigest, work: workDigest },
    }] };
    assert.deepEqual(parseOwnershipTransition(prepared), prepared);
  });

  for (const [label, invalid] of [
    ["changed image", { ...transition, files: [{ ...file, images: { ...file.images, [workDigest]: before.toString("base64") } }] }],
    ["missing image", { ...transition, files: [{ ...file, images: { [workDigest]: work.toString("base64") } }] }],
    ["repeated target", { ...transition, files: [file, file] }],
    ["escaping target", { ...transition, files: [{ ...file, path: "..\\outside.txt" }] }],
    ["invalid target name", { ...transition, files: [{ ...file, path: "a\0.txt" }] }],
  ] as const) {
    it(`preserves recovery guidance for ${label}`, () => {
      assert.throws(() => parseOwnershipTransition(invalid, "pending.json"), {
        name: "SodaError",
        code: "OWNERSHIP_TRANSITION_INVALID",
        hint: "Run sd recovery scan. Keep pending state and all recovery archives before retrying.",
      });
    });
  }
});
