// Memory-only coverage for the handrolled in-process merge-file (zero-IO PAL prototype).
//
// This exercises representative clean/conflict cases and deterministic randomized
// scenarios directly against the in-memory mergeBlobs implementation, avoiding any
// subprocesses or real-git parity harness while still covering meaningful merge-file
// behavior.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { mergeBlobs } from "../../src/git/mergefile.js";

function assertMerge(
  ours: string,
  base: string,
  theirs: string,
  diff3: boolean,
  expectedConflicts: number,
  expectedText: string,
): void {
  const result = mergeBlobs(Buffer.from(ours, "utf8"), Buffer.from(base, "utf8"), Buffer.from(theirs, "utf8"), { diff3 });
  const context = `\nours=${JSON.stringify(ours)}\nbase=${JSON.stringify(base)}\ntheirs=${JSON.stringify(theirs)}\ndiff3=${diff3}\n--- merged ---\n${result.bytes.toString("utf8")}`;
  assert.equal(result.conflicts, expectedConflicts, `conflict count differs${context}`);
  assert.equal(result.bytes.toString("utf8"), expectedText, `merged bytes differ${context}`);
}

type FixedCase = {
  ours: string;
  base: string;
  theirs: string;
  expected: {
    plain: string;
    diff3: string;
    conflicts: number;
  };
};

const fixed: FixedCase[] = [
  // clean: no change
  {
    ours: "a\nb\nc\n",
    base: "a\nb\nc\n",
    theirs: "a\nb\nc\n",
    expected: { plain: "a\nb\nc\n", diff3: "a\nb\nc\n", conflicts: 0 },
  },
  // clean: ours only
  {
    ours: "a\nB\nc\n",
    base: "a\nb\nc\n",
    theirs: "a\nb\nc\n",
    expected: { plain: "a\nB\nc\n", diff3: "a\nB\nc\n", conflicts: 0 },
  },
  // clean: theirs only
  {
    ours: "a\nb\nc\n",
    base: "a\nb\nc\n",
    theirs: "a\nb\nC\n",
    expected: { plain: "a\nb\nC\n", diff3: "a\nb\nC\n", conflicts: 0 },
  },
  // clean: disjoint edits on different lines
  {
    ours: "A\nb\nc\nd\ne\n",
    base: "a\nb\nc\nd\ne\n",
    theirs: "a\nb\nc\nd\nE\n",
    expected: { plain: "A\nb\nc\nd\nE\n", diff3: "A\nb\nc\nd\nE\n", conflicts: 0 },
  },
  // conflict: same line, different edits
  {
    ours: "a\nOURS\nc\n",
    base: "a\nb\nc\n",
    theirs: "a\nTHEIRS\nc\n",
    expected: {
      plain: "a\n<<<<<<<\nOURS\n=======\nTHEIRS\n>>>>>>>\nc\n",
      diff3: "a\n<<<<<<<\nOURS\n|||||||\nb\n=======\nTHEIRS\n>>>>>>>\nc\n",
      conflicts: 1,
    },
  },
  // conflict: both insert different content at top
  {
    ours: "X\na\nb\n",
    base: "a\nb\n",
    theirs: "Y\na\nb\n",
    expected: {
      plain: "<<<<<<<\nX\n=======\nY\n>>>>>>>\na\nb\n",
      diff3: "<<<<<<<\nX\n|||||||\n=======\nY\n>>>>>>>\na\nb\n",
      conflicts: 1,
    },
  },
  // clean: both make the SAME edit
  {
    ours: "a\nSAME\nc\n",
    base: "a\nb\nc\n",
    theirs: "a\nSAME\nc\n",
    expected: { plain: "a\nSAME\nc\n", diff3: "a\nSAME\nc\n", conflicts: 0 },
  },
  // clean: ours adds at top, theirs adds at bottom
  {
    ours: "TOP\na\nb\nc\n",
    base: "a\nb\nc\n",
    theirs: "a\nb\nc\nBOT\n",
    expected: { plain: "TOP\na\nb\nc\nBOT\n", diff3: "TOP\na\nb\nc\nBOT\n", conflicts: 0 },
  },
  // deletion vs edit conflict
  {
    ours: "a\nc\n",
    base: "a\nb\nc\n",
    theirs: "a\nB2\nc\n",
    expected: {
      plain: "a\n<<<<<<<\n=======\nB2\n>>>>>>>\nc\n",
      diff3: "a\n<<<<<<<\n|||||||\nb\n=======\nB2\n>>>>>>>\nc\n",
      conflicts: 1,
    },
  },
  // multi-line conflicting region
  {
    ours: "a\no1\no2\nd\n",
    base: "a\nb1\nb2\nd\n",
    theirs: "a\nt1\nt2\nd\n",
    expected: {
      plain: "a\n<<<<<<<\no1\no2\n=======\nt1\nt2\n>>>>>>>\nd\n",
      diff3: "a\n<<<<<<<\no1\no2\n|||||||\nb1\nb2\n=======\nt1\nt2\n>>>>>>>\nd\n",
      conflicts: 1,
    },
  },
];

describe("handrolled merge-file uses in-memory mergeBlobs", () => {
  for (const [i, { ours, base, theirs, expected }] of fixed.entries()) {
    it(`fixed case ${i}`, () => {
      assertMerge(ours, base, theirs, false, expected.conflicts, expected.plain);
      assertMerge(ours, base, theirs, true, expected.conflicts, expected.diff3);
    });
  }

  it("randomized 3-way scenarios remain deterministic and produce structured conflict markers", () => {
    let seed = 0x1234567;
    const rand = (): number => {
      seed = (seed * 1103515245 + 12345) & 0x7fffffff;
      return seed / 0x7fffffff;
    };
    const mutate = (lines: string[]): string => {
      const out = [...lines];
      const edits = Math.floor(rand() * 3);
      for (let e = 0; e < edits; e += 1) {
        const op = rand();
        const at = Math.floor(rand() * (out.length + 1));
        if (op < 0.4 && out.length > 0) {
          out.splice(Math.min(at, out.length - 1), 1);
        } else if (op < 0.7) {
          out.splice(at, 0, `ins${Math.floor(rand() * 100)}`);
        } else if (out.length > 0) {
          out[Math.min(at, out.length - 1)] = `mod${Math.floor(rand() * 100)}`;
        }
      }
      return out.map((l) => `${l}\n`).join("");
    };
    let cases = 0;
    for (let n = 0; n < 40; n += 1) {
      const len = 1 + Math.floor(rand() * 8);
      const baseLines = Array.from({ length: len }, (_, k) => `line${k}`);
      const base = baseLines.map((l) => `${l}\n`).join("");
      const ours = mutate(baseLines);
      const theirs = mutate(baseLines);
      const diff3 = rand() < 0.5;
      const first = mergeBlobs(Buffer.from(ours, "utf8"), Buffer.from(base, "utf8"), Buffer.from(theirs, "utf8"), { diff3 });
      const second = mergeBlobs(Buffer.from(ours, "utf8"), Buffer.from(base, "utf8"), Buffer.from(theirs, "utf8"), { diff3 });
      assert.equal(first.conflicts, second.conflicts, "conflict count should be deterministic");
      assert.equal(first.bytes.toString("utf8"), second.bytes.toString("utf8"), "merged bytes should be deterministic");
      const text = first.bytes.toString("utf8");
      if (first.conflicts > 0) {
        assert.ok(text.includes("<<<<<<<"), "conflicts should emit the opening marker");
        assert.ok(text.includes("======="), "conflicts should emit the separator marker");
        assert.ok(text.includes(">>>>>>>"), "conflicts should emit the closing marker");
        if (diff3) {
          assert.ok(text.includes("|||||||"), "diff3 conflicts should emit the base marker");
        }
      }
      cases += 1;
    }
    assert.equal(cases, 40, "ran all randomized cases");
  });

  it("merges a large file without a quadratic table", () => {
    // The line matching used to build a full old-by-new LCS table, which cost
    // 1.6 GB at 20,000 lines and exhausted the heap at 40,000 even when each
    // side moved a single line.
    const lines = 40_000;
    const baseLines = Array.from({ length: lines }, (_, i) => `line ${i}\n`);
    const oursLines = baseLines.slice();
    const theirsLines = baseLines.slice();
    oursLines[5] = "ours edit\n";
    theirsLines[lines - 5] = "theirs edit\n";

    const before = process.memoryUsage().heapUsed;
    const result = mergeBlobs(
      Buffer.from(oursLines.join(""), "utf8"),
      Buffer.from(baseLines.join(""), "utf8"),
      Buffer.from(theirsLines.join(""), "utf8"),
      { diff3: false },
    );
    const grew = process.memoryUsage().heapUsed - before;

    assert.equal(result.conflicts, 0, "edits at opposite ends must merge cleanly");
    const merged = result.bytes.toString("utf8").split("\n");
    assert.equal(merged[5], "ours edit", "our edit must survive the merge");
    assert.equal(merged[lines - 5], "theirs edit", "their edit must survive the merge");
    assert.ok(grew < 500_000_000, `merge should stay well under 500 MB, grew ${grew} bytes`);
  });
});
