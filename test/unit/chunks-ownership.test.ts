import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import {
  changeSegments,
  materializeWithOwnership,
  resolveRegions,
  staleAssignments,
  type ChunkAssignment,
} from "../../src/chunks/ownership.js";
import { baseBlob, unionBlob } from "../../src/chunks/materialize.js";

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
