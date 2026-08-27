import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { threeWayMergeBlob } from "../../src/merge/threeWayMerge.js";
import {
  parseDiff3Markers,
  chunkId,
  markerBlob3,
  present,
  type Chunk,
} from "../../src/chunks/materialize3.js";

const repoRoot = process.cwd();

/** Run git merge-file --diff3 over a triple and parse it into chunks. */
type ChunksOfResultContract = { regions: Chunk[]; markerSize: number };
function chunksOf(base: string, ours: string, theirs: string): ChunksOfResultContract {
  const r = threeWayMergeBlob(repoRoot, Buffer.from(ours), Buffer.from(base), Buffer.from(theirs), { diff3: true });
  return { regions: parseDiff3Markers(r.bytes, r.markerSize), markerSize: r.markerSize };
}

function text(b: Buffer): string {
  return b.toString("utf8");
}

/** The lines of a present conflict side (interior chunks are always present). */
function lines(side: { present: true; lines: Buffer[] } | { present: false }): Buffer[] {
  if (!side.present) {
    throw new Error("expected a present side");
  }
  return side.lines;
}

describe("materialize3 — structured 3-way conflict chunks", () => {
  it("parses a two-conflict diff3 blob into stable + conflict chunks in order", () => {
    const { regions } = chunksOf("top\nORIG\nmid\nORIG2\nbot\n", "top\nAAA\nmid\nXXX\nbot\n", "top\nBBB\nmid\nYYY\nbot\n");
    const kinds = regions.map((r) => r.kind);
    assert.deepEqual(kinds, ["stable", "conflict", "stable", "conflict", "stable"], "stable/conflict/stable/conflict/stable");

    const c1 = /* SAFETY: asserted as Extract<Chunk, { kind: "conflict" }>. */ regions[1] as Extract<Chunk, { kind: "conflict" }>;
    assert.equal(text(Buffer.concat(lines(c1.ours))), "AAA\n");
    assert.equal(text(Buffer.concat(lines(c1.base))), "ORIG\n");
    assert.equal(text(Buffer.concat(lines(c1.theirs))), "BBB\n");
    const c2 = /* SAFETY: asserted as Extract<Chunk, { kind: "conflict" }>. */ regions[3] as Extract<Chunk, { kind: "conflict" }>;
    assert.equal(text(Buffer.concat(lines(c2.ours))), "XXX\n");
    assert.equal(text(Buffer.concat(lines(c2.theirs))), "YYY\n");
  });

  it("preserves a clean edit made outside the conflict span in the stable chunk", () => {
    // ours cleanly changes L1 (theirs does not) AND conflicts on C. git auto-merges
    // the clean L1 edit into stable content; the conflict stays a conflict. The
    // stable bytes are the MERGED result (OURS-STABLE), so a resolution toward
    // EITHER side keeps the clean ours edit and only the conflict span differs.
    const { regions, markerSize } = chunksOf(
      "L1\nL2\nC\nEND\n",
      "OURS-STABLE\nL2\nAAA\nEND\n",
      "L1\nL2\nBBB\nEND\n",
    );
    const conflicts = regions.filter((r): r is Extract<Chunk, { kind: "conflict" }> => r.kind === "conflict");
    assert.equal(conflicts.length, 1, "exactly one conflict (the clean L1 edit is not a conflict)");

    const takeTheirs = new Map(conflicts.map((c) => [c.id, { kind: "take-ref" as const, ref: "theirs" as const }]));
    assert.equal(
      text(markerBlob3(regions, takeTheirs, markerSize)),
      "OURS-STABLE\nL2\nBBB\nEND\n",
      "resolving toward theirs keeps the clean ours edit and takes theirs for the conflict",
    );
    const takeOurs = new Map(conflicts.map((c) => [c.id, { kind: "take-ref" as const, ref: "ours" as const }]));
    assert.equal(text(markerBlob3(regions, takeOurs, markerSize)), "OURS-STABLE\nL2\nAAA\nEND\n", "all-ours equals ours");
  });

  it("gives each conflict a content-addressed id that changes when any side changes", () => {
    const a = chunkId(present([Buffer.from("ORIG\n")]), present([Buffer.from("AAA\n")]), present([Buffer.from("BBB\n")]));
    const sameAgain = chunkId(present([Buffer.from("ORIG\n")]), present([Buffer.from("AAA\n")]), present([Buffer.from("BBB\n")]));
    const oursDiffers = chunkId(present([Buffer.from("ORIG\n")]), present([Buffer.from("AAA2\n")]), present([Buffer.from("BBB\n")]));
    assert.equal(a, sameAgain, "same triple -> same id");
    assert.notEqual(a, oursDiffers, "a changed side -> a different id");
    // The id parsed from a real conflict matches chunkId over its sides.
    const { regions } = chunksOf("top\nORIG\nbot\n", "top\nAAA\nbot\n", "top\nBBB\nbot\n");
    const c = regions.find((r): r is Extract<Chunk, { kind: "conflict" }> => r.kind === "conflict")!;
    assert.equal(c.id, chunkId(c.base, c.ours, c.theirs), "chunk id is chunkId over its sides");
  });

  it("renders unresolved markers containing both sides, ordered, at the marker size", () => {
    const { regions, markerSize } = chunksOf("top\nORIG\nbot\n", "top\nAAA\nbot\n", "top\nBBB\nbot\n");
    const rendered = text(markerBlob3(regions, new Map(), markerSize));
    const out = rendered.split("\n");
    assert.ok(out.some((l) => l.startsWith("<".repeat(markerSize))), "ours fence");
    assert.ok(out.some((l) => l === "=".repeat(markerSize)), "separator fence");
    assert.ok(out.some((l) => l.startsWith(">".repeat(markerSize))), "theirs fence");
    // Order: top (stable), ours, theirs, bot (stable).
    assert.match(rendered, /top\n<+[^\n]*\nAAA\n=+\nBBB\n>+[^\n]*\nbot\n/, "chunks render in file order with both sides");
  });

  it("applies a per-chunk decision: accept one side, leave the other conflict markered", () => {
    const { regions, markerSize } = chunksOf("top\nORIG\nmid\nORIG2\nbot\n", "top\nAAA\nmid\nXXX\nbot\n", "top\nBBB\nmid\nYYY\nbot\n");
    const conflicts = regions.filter((r): r is Extract<Chunk, { kind: "conflict" }> => r.kind === "conflict");
    // Resolve only the first conflict to ours; leave the second unresolved.
    const decisions = new Map([[conflicts[0].id, { kind: "take-ref" as const, ref: "ours" as const }]]);
    const rendered = text(markerBlob3(regions, decisions, markerSize));
    assert.match(rendered, /top\nAAA\nmid\n/, "the resolved first conflict shows only the accepted ours side, no markers");
    assert.ok(rendered.includes("<".repeat(markerSize)), "the unresolved second conflict still has markers");
    assert.match(rendered, /XXX\n=+\nYYY\n/, "the second conflict still shows both sides");
  });

  it("fully resolves a file to one side with no markers when every conflict is decided", () => {
    const { regions, markerSize } = chunksOf("top\nORIG\nmid\nORIG2\nbot\n", "top\nAAA\nmid\nXXX\nbot\n", "top\nBBB\nmid\nYYY\nbot\n");
    const conflicts = regions.filter((r): r is Extract<Chunk, { kind: "conflict" }> => r.kind === "conflict");
    const decisions = new Map(conflicts.map((c) => [c.id, { kind: "take-ref" as const, ref: "theirs" as const }]));
    const rendered = text(markerBlob3(regions, decisions, markerSize));
    assert.equal(rendered, "top\nBBB\nmid\nYYY\nbot\n", "all-theirs resolution equals theirs, no markers");
    assert.ok(!rendered.includes("<".repeat(markerSize)), "no conflict markers remain");
  });
});
