import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { alignLines, assignAll, type DiffSegment } from "../../src/chunks/align.js";
import { baseBlob, unionBlob, materializeClBlob } from "../../src/chunks/materialize.js";

function b(s: string): Buffer {
  return Buffer.from(s, "utf8");
}

// Round-trip oracle: for ANY (head, work), the alignment must reconstruct both
// sides exactly. base(assignAll) == head and union(assignAll) == work, and the
// owning CL materializes to work while a non-owner materializes to head.
function assertRoundTrip(head: string, work: string): void {
  const segs = alignLines(b(head), b(work));
  const regions = assignAll(segs, "default");
  assert.deepEqual(baseBlob(regions), b(head), `base != head for ${JSON.stringify([head, work])}`);
  assert.deepEqual(unionBlob(regions), b(work), `union != work for ${JSON.stringify([head, work])}`);
  assert.deepEqual(materializeClBlob(regions, "default"), b(work), "owner should materialize to work");
  assert.deepEqual(materializeClBlob(regions, "other"), b(head), "non-owner should materialize to head");
}

describe("chunks/align round-trip oracle", () => {
  const pairs: Array<[string, string]> = [
    ["", ""],
    ["a\n", "a\n"],
    ["a\nb\nc\n", "a\nb\nc\n"],
    ["a\nb\nc\n", "a\nB\nc\n"],
    ["a\nb\nc\n", "a\nc\n"],
    ["a\nc\n", "a\nb\nc\n"],
    ["", "new\nlines\n"],
    ["old\nlines\n", ""],
    ["a\nb\n", "x\ny\n"],
    ["keep\nold\nkeep2\n", "keep\nnew\nkeep2\n"],
    ["1\n2\n3\n4\n5\n", "1\n2\nX\n4\n5\n"],
    ["a\r\nb\r\n", "a\r\nB\r\n"],
    ["nofinal", "nofinal2"],
    ["a\nb", "a\nb\nc"],
  ];
  for (const [head, work] of pairs) {
    it(`reconstructs ${JSON.stringify([head, work])}`, () => {
      assertRoundTrip(head, work);
    });
  }
});

describe("chunks/align segment structure", () => {
  it("identical files produce one common segment and no change segments", () => {
    const segs = alignLines(b("a\nb\nc\n"), b("a\nb\nc\n"));
    assert.equal(segs.filter((s) => s.kind === "change").length, 0);
    assert.deepEqual(segs, [
      { kind: "common", headStart: 0, workStart: 0, lines: [b("a\n"), b("b\n"), b("c\n")] },
    ] as DiffSegment[]);
  });

  it("a single replaced middle line yields common / change / common", () => {
    const segs = alignLines(b("a\nb\nc\n"), b("a\nB\nc\n"));
    assert.equal(segs.length, 3);
    assert.equal(segs[0].kind, "common");
    assert.equal(segs[1].kind, "change");
    assert.equal(segs[2].kind, "common");
    const change = segs[1];
    assert.ok(change.kind === "change");
    assert.deepEqual(change.headLines, [b("b\n")]);
    assert.deepEqual(change.newLines, [b("B\n")]);
  });

  it("a pure insertion has empty headLines", () => {
    const segs = alignLines(b("a\nc\n"), b("a\nb\nc\n"));
    const change = segs.find((s) => s.kind === "change");
    assert.ok(change && change.kind === "change");
    assert.deepEqual(change.headLines, []);
    assert.deepEqual(change.newLines, [b("b\n")]);
  });

  it("a pure deletion has empty newLines", () => {
    const segs = alignLines(b("a\nb\nc\n"), b("a\nc\n"));
    const change = segs.find((s) => s.kind === "change");
    assert.ok(change && change.kind === "change");
    assert.deepEqual(change.headLines, [b("b\n")]);
    assert.deepEqual(change.newLines, []);
  });
});
