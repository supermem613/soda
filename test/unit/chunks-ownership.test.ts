import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { createHash } from "node:crypto";
import {
  changeSegments,
  chunkSignature,
  chunkViews,
  checkpointChunkViews,
  materializeWithOwnership,
  resolveRegions,
  staleAssignments,
  resolveCheckpointOwnership,
  projectCheckpointOwnership,
  ownershipRegionRef,
  selectOwnershipRegions,
  type ChunkAssignment,
} from "../../src/chunks/ownership.js";
import { baseBlob, unionBlob } from "../../src/chunks/materialize.js";
import { createOwnershipCheckpoint, type OwnershipClaim } from "../../src/chunks/checkpoint.js";

function b(s: string): Buffer {
  return Buffer.from(s, "utf8");
}

// HEAD: 1..5; worktree edits line 2 (B) and line 4 (D) — two separate change
// segments. Assign the first to cl-a, leave the second on default.
const HEAD = b("1\n2\n3\n4\n5\n");
const WORK = b("1\nB\n3\nD\n5\n");

describe("chunks/ownership change segments", () => {
  it("finds the two independent change segments with HEAD anchors", () => {
    const segs = changeSegments(HEAD, WORK);
    assert.equal(segs.length, 2);
    assert.deepEqual(segs[0].headLines, [b("2\n")]);
    assert.equal(segs[0].headStart, 1);
    assert.equal(segs[0].headLines.length, 1);
    assert.deepEqual(segs[1].headLines, [b("4\n")]);
    assert.equal(segs[1].headStart, 3);
  });
});

describe("chunks/ownership materialize with assignments", () => {
  const assignToA: ChunkAssignment[] = [{ headStart: 1, headLines: 1, cl: "cl-a" }];

  it("round-trips base and union regardless of assignment", () => {
    const regions = resolveRegions(HEAD, WORK, assignToA);
    assert.deepEqual(baseBlob(regions), HEAD);
    assert.deepEqual(unionBlob(regions), WORK);
  });

  it("cl-a contributes only its assigned chunk", () => {
    // cl-a owns line 2's change; line 4's change belongs to default, so cl-a's
    // blob keeps HEAD's line 4.
    assert.deepEqual(materializeWithOwnership(HEAD, WORK, assignToA, "cl-a"), b("1\nB\n3\n4\n5\n"));
  });

  it("default contributes everything not assigned away", () => {
    // default owns line 4's change; line 2 belongs to cl-a, so default keeps
    // HEAD's line 2.
    assert.deepEqual(materializeWithOwnership(HEAD, WORK, assignToA, "default"), b("1\n2\n3\nD\n5\n"));
  });

  it("with no assignments default owns both changes (whole-file)", () => {
    assert.deepEqual(materializeWithOwnership(HEAD, WORK, [], "default"), WORK);
  });

  it("whole-file ownership in a named CL falls back to that CL, not default", () => {
    // No chunk assignments means the named CL owns the whole file; unassigned
    // changes must fall back to the submitting CL so its commit includes them.
    assert.deepEqual(materializeWithOwnership(HEAD, WORK, [], "side", "side"), WORK);
  });

  it("split file: unassigned chunks fall back to default for a named CL", () => {
    const assignToSide: ChunkAssignment[] = [{ headStart: 1, headLines: 1, cl: "side" }];
    assert.deepEqual(
      materializeWithOwnership(HEAD, WORK, assignToSide, "side", "default"),
      b("1\nB\n3\n4\n5\n"),
    );
  });
});

describe("chunks/ownership signature rebind", () => {
  const head = b("a\nb\nc\n");
  const work = b("a\nB\nc\n");
  const sig = chunkSignature([b("b\n")], [b("B\n")]);

  it("rebinds a chunk by unique signature when the position anchor is stale", () => {
    const stale: ChunkAssignment[] = [{ headStart: 99, headLines: 1, cl: "cl-x", sig }];
    assert.deepEqual(materializeWithOwnership(head, work, stale, "cl-x", "default"), work);
  });

  it("does not capture both of two identical chunks from one assignment", () => {
    const dupHead = b("b\nx\nb\n");
    const dupWork = b("B\nx\nB\n");
    const dupSig = chunkSignature([b("b\n")], [b("B\n")]);
    const one: ChunkAssignment[] = [{ headStart: 0, headLines: 1, cl: "cl-x", sig: dupSig }];
    const regions = resolveRegions(dupHead, dupWork, one, "default");
    const owners = regions.filter((r) => r.kind === "edit").map((r) => (/* SAFETY: asserted as { cl: string }. */ r as { cl: string }).cl);
    assert.equal(owners.filter((o) => o === "cl-x").length, 1, "cl-x must own exactly one identical chunk");
  });
});

describe("chunks/ownership stale detection", () => {
  it("flags an assignment whose anchor no longer matches a change", () => {
    const stale: ChunkAssignment[] = [{ headStart: 99, headLines: 1, cl: "cl-a" }];
    assert.deepEqual(staleAssignments(HEAD, WORK, stale), stale);
  });

  it("does not flag an assignment that still matches", () => {
    const live: ChunkAssignment[] = [{ headStart: 1, headLines: 1, cl: "cl-a" }];
    assert.deepEqual(staleAssignments(HEAD, WORK, live), []);
  });
});

describe("chunks/ownership chunkViews", () => {
  it("reports both chunks with worktree ranges, HEAD anchors, and default owners", () => {
    const views = chunkViews(HEAD, WORK, []);
    assert.equal(views.length, 2);
    assert.deepEqual(views[0], {
      index: 0,
      worktreeStart: 2,
      worktreeLines: 1,
      headStart: 2,
      headLines: 1,
      cl: "default",
    });
    assert.deepEqual(views[1], {
      index: 1,
      worktreeStart: 4,
      worktreeLines: 1,
      headStart: 4,
      headLines: 1,
      cl: "default",
    });
  });

  describe("checkpoint ownership projections", () => {
    function read(claims: OwnershipClaim[], post = ["BC\n"]) {
      const base = b("1\n2\n3\n4\n5\n");
      const work = b(["A\n", "2\n", ...post, "5\n"].join(""));
      const checkpoint = createOwnershipCheckpoint({
        kind: "text",
        baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
        base: base.toString("base64"), work: work.toString("base64"),
        regions: [
          { id: "a", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
          { id: "keep-1", kind: "keep", baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 },
          { id: "bc", kind: "unresolved", claims, baseStart: 2, baseLines: 2, workStart: 2, workLines: post.length },
          { id: "keep-4", kind: "keep", baseStart: 4, baseLines: 1, workStart: 2 + post.length, workLines: 1 },
        ],
      });
      if (checkpoint.kind !== "text") {
        throw new Error("fixture must be a text checkpoint");
      }
      return resolveCheckpointOwnership({
        path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1", basis: checkpoint,
        baseIdentity: checkpoint.baseIdentity, base, work,
      });
    }

    it("exposes separate source-bound actions for adjacent owners in one presentation block", () => {
      const base = b("a\nb\nc\n");
      const work = b("A\nB\nc\n");
      const baseIdentity = { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") };
      const basis = createOwnershipCheckpoint({
        kind: "text", baseIdentity, base: base.toString("base64"), work: work.toString("base64"),
        regions: [
          { id: "a", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
          { id: "b", kind: "edit", cl: "B", baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 },
          { id: "keep", kind: "keep", baseStart: 2, baseLines: 1, workStart: 2, workLines: 1 },
        ],
      });
      const result = resolveCheckpointOwnership({
        path: "adjacent.txt", depotPath: "//soda/adjacent.txt", pendingRevision: "pending-1", basis, baseIdentity, base, work,
      });
      const saved = JSON.stringify(result);
      const views = checkpointChunkViews(result);
      assert.deepEqual(views.map((view) => view.status === "resolved"
        ? [view.cl, view.worktreeStart, view.worktreeLines, view.headStart, view.headLines] : ["unresolved"]),
      [["A", 1, 1, 1, 1], ["B", 2, 1, 2, 1]]);
      assert.deepEqual(views.map((view) => selectOwnershipRegions(result, { kind: "region", ref: view.regionRef })
        .map((region) => region.kind === "edit" ? region.cl : region.kind)), [["A"], ["B"]]);
      assert.deepEqual(views.map((view) => view.sourceToken), [result.sourceToken, result.sourceToken]);
      assert.equal(JSON.stringify(result), saved);
    });

    it("exposes a complete ambiguity component with its prior claims and current extent", () => {
      const claims = [{ id: "b", cl: "B" }, { id: "c", cl: "C" }];
      const result = read(claims, ["B\n", "C\n"]);
      const views = checkpointChunkViews(result);
      const component = views.find((view) => view.status === "unresolved");
      if (!component || component.status !== "unresolved") {
        throw new Error("view must retain the unresolved component");
      }
      assert.deepEqual(component.claims, claims);
      assert.deepEqual([component.index, component.worktreeStart, component.worktreeLines, component.headStart, component.headLines],
        [1, 3, 2, 3, 2]);
      assert.deepEqual(selectOwnershipRegions(result, { kind: "region", ref: component.regionRef })
        .map((region) => region.kind), ["unresolved"]);
    });

    it("projects a resolved owner beside bounded ambiguity without capturing sibling bytes", () => {
      const result = read([{ id: "b", cl: "B" }, { id: "c", cl: "C" }]);
      assert.deepEqual(projectCheckpointOwnership(result, "A", "include"), b("A\n2\n3\n4\n5\n"));
      assert.deepEqual(projectCheckpointOwnership(result, "A", "exclude"), b("1\n2\nBC\n5\n"));
    });

    it("selects a complete ambiguity component by reference and refuses a partial range", () => {
      const result = read([{ id: "b", cl: "B" }, { id: "c", cl: "C" }], ["B\n", "C\n"]);
      if (result.regions === null) {
        throw new Error("fixture must have bounded regions");
      }
      const region = result.regions.find((item) => item.id === "bc")!;
      assert.deepEqual(selectOwnershipRegions(result, { kind: "region", ref: ownershipRegionRef(result, region) }), [region]);
      assert.deepEqual(selectOwnershipRegions(result, { kind: "range", start: 3, end: 4 }), [region]);
      assert.throws(() => selectOwnershipRegions(result, { kind: "range", start: 3, end: 3 }), {
        name: "SodaError", code: "OWNERSHIP_UNRESOLVED", exitCode: 1,
      });
    });

    it("rejects a region reference after any bound source identity changes", () => {
      const input = {
        path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1",
        basis: { kind: "whole-file" as const, cl: "A" },
        baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(HEAD).digest("hex") },
        base: HEAD, work: WORK,
      };
      const before = resolveCheckpointOwnership(input);
      if (before.regions === null) {
        throw new Error("whole-file ownership must have bounded regions");
      }
      const region = before.regions.find((item) => item.kind === "edit")!;
      const ref = ownershipRegionRef(before, region);
      const changedBase = b("1\nother\n3\n4\n5\n");
      for (const change of [
        { work: b("1\nC\n3\nD\n5\n") },
        { pendingRevision: "pending-2" },
        { depotPath: "//soda/other.txt" },
        { basis: { kind: "whole-file" as const, cl: "B" } },
        { baseIdentity: { ...input.baseIdentity, commit: "c".repeat(40) } },
        { baseIdentity: { ...input.baseIdentity, blob: "d".repeat(40) } },
        { base: changedBase, baseIdentity: { ...input.baseIdentity, digest: createHash("sha256").update(changedBase).digest("hex") } },
      ]) {
        assert.throws(() => selectOwnershipRegions(resolveCheckpointOwnership({ ...input, ...change }), { kind: "region", ref }), {
          name: "SodaError", code: "OWNERSHIP_CHANGED", exitCode: 1,
        });
      }
    });

    it("refuses a scoped projection when the ambiguity candidates include that owner", () => {
      assert.throws(() => projectCheckpointOwnership(
        read([{ id: "a-unknown", cl: "A" }, { id: "c", cl: "C" }]), "A", "include",
      ), { name: "SodaError", code: "OWNERSHIP_UNRESOLVED", exitCode: 1 });
    });

    it("seeds every prior whole-file edit with its named owner without changing its inputs", () => {
      const input = {
        path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1",
        basis: { kind: "whole-file" as const, cl: "A" },
        baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(HEAD).digest("hex") },
        base: HEAD, work: WORK,
      };
      const snapshot = JSON.stringify(input);
      const result = resolveCheckpointOwnership(input);
      assert.deepEqual(projectCheckpointOwnership(result, "A", "include"), WORK);
      assert.deepEqual(projectCheckpointOwnership(result, "A", "exclude"), HEAD);
      assert.equal(JSON.stringify(input), snapshot);
    });

    it("uses the current base and transported post-images for a disjoint HEAD change", () => {
      const originalBase = b("a\nb\n");
      const original = createOwnershipCheckpoint({
        kind: "text",
        baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(originalBase).digest("hex") },
        base: originalBase.toString("base64"), work: b("A\nb\n").toString("base64"),
        regions: [
          { id: "a", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 },
          { id: "keep", kind: "keep", baseStart: 1, baseLines: 1, workStart: 1, workLines: 1 },
        ],
      });
      const base = b("prefix\na\nb\n");
      const result = resolveCheckpointOwnership({
        path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1", basis: original,
        baseIdentity: { commit: "c".repeat(40), blob: "d".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
        base, work: b("prefix\nA\nb\n"),
      });
      assert.deepEqual(projectCheckpointOwnership(result, "A", "include"), b("prefix\nA\nb\n"));
      assert.deepEqual(projectCheckpointOwnership(result, "A", "exclude"), base);
    });

    it("requires repair of unknown file extent even for a non-candidate owner", () => {
      const original = createOwnershipCheckpoint({
        kind: "unresolved-file", baseIdentity: null, base: null, work: null, claims: [{ id: "a", cl: "A" }],
      });
      const result = resolveCheckpointOwnership({
        path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1", basis: original,
        baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(HEAD).digest("hex") },
        base: HEAD, work: WORK,
      });
      assert.throws(() => projectCheckpointOwnership(result, "B", "include"), {
        name: "SodaError", code: "OWNERSHIP_UNRESOLVED", exitCode: 1,
      });
      assert.throws(() => checkpointChunkViews(result), {
        name: "SodaError", code: "OWNERSHIP_UNRESOLVED", exitCode: 1,
      });
    });

    it("requests a fresh read when the identified base does not match the supplied bytes", () => {
      assert.throws(() => resolveCheckpointOwnership({
        path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1",
        basis: { kind: "whole-file", cl: "A" },
        baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: "0".repeat(64) },
        base: HEAD, work: WORK,
      }), { name: "SodaError", code: "OWNERSHIP_CHANGED", exitCode: 1 });
    });

    it("preserves a deletion and a sibling replacement at the same work anchor", () => {
      const base = b("a\nb\n");
      const original = createOwnershipCheckpoint({
        kind: "text",
        baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
        base: base.toString("base64"), work: b("B\n").toString("base64"),
        regions: [
          { id: "a", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 0 },
          { id: "b", kind: "edit", cl: "B", baseStart: 1, baseLines: 1, workStart: 0, workLines: 1 },
        ],
      });
      if (original.kind !== "text") {
        throw new Error("fixture must be a text checkpoint");
      }
      const result = resolveCheckpointOwnership({
        path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1", basis: original,
        baseIdentity: original.baseIdentity, base, work: b("C\n"),
      });
      assert.deepEqual(projectCheckpointOwnership(result, "A", "include"), b("b\n"));
      assert.deepEqual(projectCheckpointOwnership(result, "A", "exclude"), b("a\nC\n"));
      assert.deepEqual(projectCheckpointOwnership(result, "B", "include"), b("a\nC\n"));
    });

    it("selects only the referenced deletion at a shared or EOF anchor", () => {
      for (const deletionFirst of [true, false]) {
        const base = b("a\nb\n");
        const deletion = {
          id: "a", kind: "edit" as const, cl: "A", baseStart: deletionFirst ? 0 : 1,
          baseLines: 1, workStart: deletionFirst ? 0 : 1, workLines: 0,
        };
        const replacement = {
          id: "b", kind: "edit" as const, cl: "B", baseStart: deletionFirst ? 1 : 0, baseLines: 1, workStart: 0, workLines: 1,
        };
        const original = createOwnershipCheckpoint({
          kind: "text",
          baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
          base: base.toString("base64"), work: b("B\n").toString("base64"),
          regions: deletionFirst ? [deletion, replacement] : [replacement, deletion],
        });
        if (original.kind !== "text") {
          throw new Error("fixture must be a text checkpoint");
        }
        const result = resolveCheckpointOwnership({
          path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1", basis: original,
          baseIdentity: original.baseIdentity, base, work: b("C\n"),
        });
        if (result.regions === null) {
          throw new Error("fixture must have bounded regions");
        }
        const current = result.regions.find((region) => region.id === "a")!;
        const view = checkpointChunkViews(result).find((item) => item.regionId === "a")!;
        assert.deepEqual([view.worktreeStart, view.worktreeLines], [deletionFirst ? 1 : 2, 0]);
        assert.deepEqual(selectOwnershipRegions(result, { kind: "region", ref: view.regionRef })
          .map((region) => region.id), ["a"]);
        assert.deepEqual(selectOwnershipRegions(result, { kind: "region", ref: ownershipRegionRef(result, current) })
          .map((region) => region.id), ["a"]);
        assert.deepEqual(selectOwnershipRegions(result, { kind: "range", start: current.workStart + 1, end: current.workStart + 1 })
          .map((region) => region.id), deletionFirst ? ["a", "b"] : ["a"]);
        assert.deepEqual(projectCheckpointOwnership(result, "B", "include"), b(deletionFirst ? "a\nC\n" : "C\nb\n"));
      }
    });

    it("blocks a sibling projection when a changed base leaves an unknown extent", () => {
      const originalBase = b("a\n");
      const original = createOwnershipCheckpoint({
        kind: "text",
        baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(originalBase).digest("hex") },
        base: originalBase.toString("base64"), work: b("A\n").toString("base64"),
        regions: [{ id: "a", kind: "edit", cl: "A", baseStart: 0, baseLines: 1, workStart: 0, workLines: 1 }],
      });
      const base = b("b\n");
      assert.throws(() => projectCheckpointOwnership(resolveCheckpointOwnership({
        path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1", basis: original,
        baseIdentity: { commit: "c".repeat(40), blob: "d".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
        base, work: b("A\n"),
      }), "B", "include"), { name: "SodaError", code: "OWNERSHIP_UNRESOLVED", exitCode: 1 });
    });

    it("preserves the complete unchanged block when initial ownership exceeds the display search bound", () => {
      const shorter = Array<string>(5_000).fill("a\n");
      const longer = Array<string>(6_000).fill("b\n");
      const base = b([...shorter, ...longer].join(""));
      const result = resolveCheckpointOwnership({
        path: "shared.txt", depotPath: "//soda/shared.txt", pendingRevision: "pending-1",
        basis: { kind: "whole-file", cl: "A" },
        baseIdentity: { commit: "a".repeat(40), blob: "b".repeat(40), digest: createHash("sha256").update(base).digest("hex") },
        base, work: b([...longer, ...shorter].join("")),
      });
      assert.equal(result.status === "resolved"
        ? result.regions.filter((region) => region.kind === "keep").reduce((sum, region) => sum + region.baseLines, 0)
        : "unresolved", longer.length);
    });
  });

  it("tags only the assigned chunk with its owning CL", () => {
    const assignFirst: ChunkAssignment[] = [{ headStart: 1, headLines: 1, cl: "cl-a" }];
    const views = chunkViews(HEAD, WORK, assignFirst);
    assert.equal(views[0].cl, "cl-a", "first chunk owned by cl-a");
    assert.equal(views[1].cl, "default", "second chunk still default");
  });

  it("uses the given fallback CL for unassigned chunks", () => {
    const views = chunkViews(HEAD, WORK, [], "side");
    assert.ok(views.every((v) => v.cl === "side"), "fallback owns every unassigned chunk");
  });
});
