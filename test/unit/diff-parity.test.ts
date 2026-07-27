// In-process diff coverage for the handrolled unified diff (zero-IO PAL).
//
// soda consumes only the hunk portion of git's diff (clDiff strips everything
// before the first `@@`). This test locks in the hunk stream emitted by the
// in-memory `diffNoIndex` implementation using deterministic fixtures and seeded
// scenarios, avoiding any real subprocesses.
//
// Scope warning: this is a GOLDEN test of the in-process implementation, not a
// comparison with git. Passing here proves the hunk stream is stable, not that
// it agrees with what real git would emit. Agreement is asserted separately in
// test/contracts/git/diff-noindex-parity.test.ts, which runs real git. That
// distinction matters because the memory PAL renders every component-test diff
// with this implementation while production uses git.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { diffNoIndex } from "../../src/git/diff.js";

/** Everything from the first `@@` line onward -- the part soda emits. */
function chunkOnly(s: string): string {
  const i = s.search(/^@@ /m);
  return i === -1 ? "" : s.slice(i);
}

function hunkFor(left: string, right: string): string {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "dfp-")));
  try {
    const lp = path.join(dir, "l");
    const rp = path.join(dir, "r");
    fs.writeFileSync(lp, left);
    fs.writeFileSync(rp, right);
    const args = ["diff", "--no-index", "--no-color", "--", lp, rp];
    return chunkOnly(diffNoIndex(args).stdout.toString("utf8"));
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

function assertChunk(left: string, right: string, expected: string): void {
  const actual = hunkFor(left, right);
  const ctx = `\nleft=${JSON.stringify(left)}\nright=${JSON.stringify(right)}\n--- actual ---\n${actual}\n--- expected ---\n${expected}`;
  assert.equal(actual, expected, `hunk bytes differ${ctx}`);
}

const fixed: Array<[string, string, string]> = [
  ["a\nb\nc\nd\ne\nf\ng\n", "a\nb\nc\nX\ne\nf\ng\n", "@@ -1,7 +1,7 @@\n a\n b\n c\n-d\n+X\n e\n f\n g\n"],
  ["a\nb\nc\nd\ne\nf\ng\n", "a\nb\nc\nd\ne\nf\ng\nh\n", "@@ -5,3 +5,4 @@ d\n e\n f\n g\n+h\n"],
  ["x\ny\nz\n", "x\ny\nz", "@@ -1,3 +1,3 @@\n x\n y\n-z\n+z\n\\ No newline at end of file\n"],
  ["x\ny\nz", "x\ny\nz\n", "@@ -1,3 +1,3 @@\n x\n y\n-z\n\\ No newline at end of file\n+z\n"],
  ["a\nb\nc\n", "a\nc\n", "@@ -1,3 +1,2 @@\n a\n-b\n c\n"],
  ["a\nc\n", "a\nb\nc\n", "@@ -1,2 +1,3 @@\n a\n+b\n c\n"],
  ["1\n2\n3\n4\n5\n6\n7\n8\n9\n", "1\n2\n3\nX\n5\n6\n7\nY\n9\n", "@@ -1,9 +1,9 @@\n 1\n 2\n 3\n-4\n+X\n 5\n 6\n 7\n-8\n+Y\n 9\n"],
  ["", "new\ncontent\n", "@@ -0,0 +1,2 @@\n+new\n+content\n"],
  ["old\ncontent\n", "", "@@ -1,2 +0,0 @@\n-old\n-content\n"],
  ["same\n", "same\n", ""],
  ["fn foo\n  a\n  b\n  c\n", "fn foo\n  a\n  CHANGED\n  c\n", "@@ -1,4 +1,4 @@\n fn foo\n   a\n-  b\n+  CHANGED\n   c\n"],
];

describe("handrolled diff emits stable in-memory hunk streams", () => {
  for (const [i, [left, right, expected]] of fixed.entries()) {
    it(`fixed case ${i}`, () => {
      assertChunk(left, right, expected);
    });
  }

  it("deterministic seeded scenarios stay stable", () => {
    let seed = 0x2bad4d2;
    const rand = (): number => {
      seed = (seed * 1103515245 + 12345) & 0x7fffffff;
      return seed / 0x7fffffff;
    };
    const mutate = (lines: string[]): string[] => {
      const out = [...lines];
      const edits = Math.floor(rand() * 4);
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
      return out;
    };

    for (let n = 0; n < 20; n += 1) {
      const len = 1 + Math.floor(rand() * 8);
      const baseLines = Array.from({ length: len }, (_, k) => `line${k}`);
      const left = baseLines.map((l) => `${l}\n`).join("");
      const rightLines = mutate(baseLines);
      const right = rightLines.map((l) => `${l}\n`).join("");
      const first = hunkFor(left, right);
      const second = hunkFor(left, right);
      assert.equal(first, second, `hunk output should be deterministic for ${JSON.stringify({ left, right })}`);
      if (left === right) {
        assert.equal(first, "");
      } else {
        assert.match(first, /^@@ /m);
      }
    }
  });
});
