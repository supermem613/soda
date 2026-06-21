import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { splitLines, joinLines } from "../../src/chunks/lines.js";
import {
  baseBlob,
  unionBlob,
  materializeClBlob,
  materializeExcludingClBlob,
  type Region,
} from "../../src/chunks/materialize.js";

function b(s: string): Buffer {
  return Buffer.from(s, "utf8");
}

describe("chunks/lines byte-exact split/join", () => {
  const cases = [
    "",
    "a",
    "a\n",
    "a\nb\n",
    "a\nb",
    "a\n\nb\n",
    "a\r\nb\r\n",
    "a\r\nb",
    "\n",
    "no-final-newline",
  ];
  for (const c of cases) {
    it(`round-trips ${JSON.stringify(c)}`, () => {
      assert.deepEqual(joinLines(splitLines(b(c))), b(c));
    });
  }

  it("keeps CRLF and a missing final newline inside the line buffers", () => {
    const parts = splitLines(b("x\r\ny"));
    assert.equal(parts.length, 2);
    assert.deepEqual(parts[0], b("x\r\n"));
    assert.deepEqual(parts[1], b("y"));
  });
});

describe("chunks/materialize projections", () => {
  // HEAD: [X, Y]; worktree: [A, B]; X->A owned by cl-1, Y->B owned by cl-2.
  // The two changed lines are CONTIGUOUS yet owned by different changelists —
  // the case git's diff-hunk grouping cannot split.
  const contiguous: Region[] = [
    { kind: "edit", cl: "cl-1", headLines: [b("X\n")], newLines: [b("A\n")] },
    { kind: "edit", cl: "cl-2", headLines: [b("Y\n")], newLines: [b("B\n")] },
  ];

  it("baseBlob reconstructs HEAD", () => {
    assert.deepEqual(baseBlob(contiguous), b("X\nY\n"));
  });

  it("unionBlob reconstructs the worktree", () => {
    assert.deepEqual(unionBlob(contiguous), b("A\nB\n"));
  });

  it("materializes cl-1 as HEAD + only cl-1's contiguous edit", () => {
    assert.deepEqual(materializeClBlob(contiguous, "cl-1"), b("A\nY\n"));
  });

  it("materializes cl-2 as HEAD + only cl-2's contiguous edit", () => {
    assert.deepEqual(materializeClBlob(contiguous, "cl-2"), b("X\nB\n"));
  });

  it("materializes a HEAD-equal blob for an unknown changelist", () => {
    assert.deepEqual(materializeClBlob(contiguous, "nobody"), b("X\nY\n"));
  });

  it("excluding cl-1 keeps cl-2's edit and reverts cl-1's", () => {
    assert.deepEqual(materializeExcludingClBlob(contiguous, "cl-1"), b("X\nB\n"));
  });

  it("excluding cl-2 keeps cl-1's edit and reverts cl-2's", () => {
    assert.deepEqual(materializeExcludingClBlob(contiguous, "cl-2"), b("A\nY\n"));
  });
});

describe("chunks/materialize insert and delete regions", () => {
  // HEAD: [keep0, gone, keep1]; cl-1 inserts "ins" after keep0 and cl-2
  // deletes "gone". Worktree: [keep0, ins, keep1].
  const regions: Region[] = [
    { kind: "keep", lines: [b("keep0\n")] },
    { kind: "edit", cl: "cl-1", headLines: [], newLines: [b("ins\n")] },
    { kind: "edit", cl: "cl-2", headLines: [b("gone\n")], newLines: [] },
    { kind: "keep", lines: [b("keep1\n")] },
  ];

  it("base is the original HEAD", () => {
    assert.deepEqual(baseBlob(regions), b("keep0\ngone\nkeep1\n"));
  });

  it("union is the full worktree", () => {
    assert.deepEqual(unionBlob(regions), b("keep0\nins\nkeep1\n"));
  });

  it("cl-1 alone adds the insertion but keeps the deleted line", () => {
    assert.deepEqual(materializeClBlob(regions, "cl-1"), b("keep0\nins\ngone\nkeep1\n"));
  });

  it("cl-2 alone removes the deleted line but omits the insertion", () => {
    assert.deepEqual(materializeClBlob(regions, "cl-2"), b("keep0\nkeep1\n"));
  });
});

describe("chunks/materialize byte-exact terminators", () => {
  // Last line has no trailing newline; an edit changes it under CRLF.
  const regions: Region[] = [
    { kind: "keep", lines: [b("head\r\n")] },
    { kind: "edit", cl: "cl-1", headLines: [b("old")], newLines: [b("new")] },
  ];

  it("preserves CRLF and the missing final newline through reconstruction", () => {
    assert.deepEqual(baseBlob(regions), b("head\r\nold"));
    assert.deepEqual(unionBlob(regions), b("head\r\nnew"));
    assert.deepEqual(materializeClBlob(regions, "cl-1"), b("head\r\nnew"));
    assert.deepEqual(materializeClBlob(regions, "other"), b("head\r\nold"));
  });
});
