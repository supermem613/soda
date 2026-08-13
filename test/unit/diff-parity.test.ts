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

// Where an edit admits several equally valid alignments, git's xdiff slides the
// change group rather than emitting Myers' raw placement. Every expectation
// below was captured from real git and is asserted here without spawning it, so
// the fast unit suite carries the bulk of this coverage while
// test/contracts/git/diff-noindex-parity.test.ts keeps a small live sample as
// the anti-drift guard.
const ambiguousAlignment: Array<[string, string, string, string]> = [
  [
    "an inserted duplicate lands after the line it duplicates",
    "a\nX\nb\n",
    "a\nX\nX\nb\n",
    "@@ -1,3 +1,4 @@\n a\n X\n+X\n b\n",
  ],
  [
    "an insertion into a run lands at the end of the run",
    "a\nX\nX\nX\nb\n",
    "a\nX\nX\nX\nX\nb\n",
    "@@ -2,4 +2,5 @@ a\n X\n X\n X\n+X\n b\n",
  ],
  [
    "a deletion from a run takes the last line of the run",
    "a\nX\nX\nX\nb\n",
    "a\nX\nX\nb\n",
    "@@ -1,5 +1,4 @@\n a\n X\n X\n-X\n b\n",
  ],
  [
    "deleting a duplicated block takes the later copy",
    "a\np\nq\np\nq\nb\n",
    "a\np\nq\nb\n",
    "@@ -1,6 +1,4 @@\n a\n p\n q\n-p\n-q\n b\n",
  ],
  [
    "a replacement inside a run takes the last line of the run",
    "a\nX\nX\nb\n",
    "a\nX\nY\nb\n",
    "@@ -1,4 +1,4 @@\n a\n X\n-X\n+Y\n b\n",
  ],
  [
    "a separated deletion and insertion stay separate groups",
    "a\none\ntwo\nthree\nb\n",
    "a\ntwo\nthree\nfour\nb\n",
    "@@ -1,5 +1,5 @@\n a\n-one\n two\n three\n+four\n b\n",
  ],
  [
    "a function inserted between two functions",
    "func A {\n  one\n}\nfunc B {\n  two\n}\n",
    "func A {\n  one\n}\nfunc NEW {\n  new\n}\nfunc B {\n  two\n}\n",
    "@@ -1,6 +1,9 @@\n func A {\n   one\n }\n+func NEW {\n+  new\n+}\n func B {\n   two\n }\n",
  ],
  [
    "a blank separated function insertion keeps the blank with the new block",
    "func A {\n  one\n}\n\nfunc B {\n  two\n}\n",
    "func A {\n  one\n}\n\nfunc NEW {\n  new\n}\n\nfunc B {\n  two\n}\n",
    "@@ -2,6 +2,10 @@ func A {\n   one\n }\n \n+func NEW {\n+  new\n+}\n+\n func B {\n   two\n }\n",
  ],
  [
    "a nested block insertion keeps the enclosing brace as context",
    "if (a) {\n  if (b) {\n    x();\n  }\n}\n",
    "if (a) {\n  if (b) {\n    x();\n  }\n  if (c) {\n    y();\n  }\n}\n",
    "@@ -2,4 +2,7 @@ if (a) {\n   if (b) {\n     x();\n   }\n+  if (c) {\n+    y();\n+  }\n }\n",
  ],
  [
    "a duplicate appended at end of file",
    "a\nb\nb\n",
    "a\nb\nb\nb\n",
    "@@ -1,3 +1,4 @@\n a\n b\n b\n+b\n",
  ],
  [
    "a duplicate inserted at start of file",
    "b\nb\nz\n",
    "b\nb\nb\nz\n",
    "@@ -1,3 +1,4 @@\n b\n b\n+b\n z\n",
  ],
];

describe("handrolled diff slides ambiguous change groups the way git does", () => {
  for (const [name, left, right, expected] of ambiguousAlignment) {
    it(name, () => {
      assertChunk(left, right, expected);
    });
  }
});

// git keeps a change contiguous: where a deletion and an insertion can sit
// either side of a matching context line, it slides them together into one
// group rather than leaving the context line between them. Each expectation
// below was captured from real git and is reproduced without spawning it.
const contiguousGroups: Array<[string, string, string, string]> = [
  [
    "a replaced line keeps its deletion and insertion adjacent",
    "b\nc\n",
    "c\nc\n",
    "@@ -1,2 +1,2 @@\n-b\n+c\n c\n",
  ],
  [
    "two deletions merge into one group instead of straddling context",
    "\tt\na\na\n",
    "a\n",
    "@@ -1,3 +1 @@\n-\tt\n-a\n a\n",
  ],
  [
    "two insertions merge into one group instead of straddling context",
    "a\n",
    "}\na\na\n",
    "@@ -1 +1,3 @@\n+}\n+a\n a\n",
  ],
  [
    "a replacement next to a duplicate keeps one group",
    "c\ny\n",
    "y\ny\n",
    "@@ -1,2 +1,2 @@\n-c\n+y\n y\n",
  ],
  [
    "a deletion and insertion over a repeated line form one leading group",
    "f() {\nf() {\n",
    "a\nf() {\n",
    "@@ -1,2 +1,2 @@\n-f() {\n+a\n f() {\n",
  ],
];

describe("handrolled diff keeps a change group contiguous like git", () => {
  for (const [name, left, right, expected] of contiguousGroups) {
    it(name, () => {
      assertChunk(left, right, expected);
    });
  }
});

// git compacts each side independently, so a deletion can slide up to join
// other deletions while an insertion in the same neighbourhood stays put, and
// the reverse. Sliding whole mixed runs cannot express that. Each expectation
// below was captured from real git.
const independentSides: Array<[string, string, string, string]> = [
  [
    "a deletion slides up to join another while the insertion stays below",
    "\tt\na\na\n",
    "a\n\tt\n",
    "@@ -1,3 +1,2 @@\n-\tt\n-a\n a\n+\tt\n",
  ],
  [
    "an insertion slides up to join another while the deletion stays below",
    "a\n  in\n",
    "}\na\na\n",
    "@@ -1,2 +1,3 @@\n+}\n+a\n a\n-  in\n",
  ],
  [
    "an indented insertion joins the insertion above it",
    "  ret\nx\n",
    "y\n  ret\n  ret\n",
    "@@ -1,2 +1,3 @@\n+y\n+  ret\n   ret\n-x\n",
  ],
];

describe("handrolled diff compacts each side independently like git", () => {
  for (const [name, left, right, expected] of independentSides) {
    it(name, () => {
      assertChunk(left, right, expected);
    });
  }
});

// git applies the 80-character cap to the heading first and trims trailing
// blanks afterwards. Trimming first leaves a trailing space whenever the 80th
// character is one, which real source lines hit often: the signature below is
// from this repo and is 91 characters long.
const SIGNATURE = "export function catFileFiltered(sha: string, repoRelPath: string, cwd: string): GitResult {";
const PADDED = Array.from({ length: 12 }, (_, i) => `  pad${i}`);
const capLeft = [SIGNATURE, ...PADDED, "  old"].map((l) => `${l}\n`).join("");
const capRight = [SIGNATURE, ...PADDED, "  new"].map((l) => `${l}\n`).join("");

describe("handrolled diff caps the heading before trimming it, like git", () => {
  it("emits no trailing blank when the 80th character of the heading is a space", () => {
    assertChunk(
      capLeft,
      capRight,
      "@@ -11,4 +11,4 @@ export function catFileFiltered(sha: string, repoRelPath: string, cwd: string):\n   pad9\n   pad10\n   pad11\n-  old\n+  new\n",
    );
  });

  // git measures the cap in bytes, so a multi-byte character costs more of the
  // budget than a character count suggests, and the cap never splits one. The
  // em dash below is one character but three bytes.
  it("measures the heading cap in bytes, not characters", () => {
    const heading = 'describe("preResolveChunks \u2014 classify a conflict against the chunk cache", () => {';
    const left = [heading, ...PADDED, "  old"].map((l) => `${l}\n`).join("");
    const right = [heading, ...PADDED, "  new"].map((l) => `${l}\n`).join("");
    assertChunk(
      left,
      right,
      '@@ -11,4 +11,4 @@ describe("preResolveChunks \u2014 classify a conflict against the chunk cache", ()\n   pad9\n   pad10\n   pad11\n-  old\n+  new\n',
    );
  });
});

/**
 * Verify every hunk against the slice of each side it claims to describe. A
 * hunk only covers the lines named in its `@@` header, so the comparison has
 * to be made against that range rather than the whole file.
 */
function assertHunksDescribe(hunkText: string, left: string, right: string): void {
  const leftLines = left.split("\n").slice(0, -1).map((l) => `${l}\n`);
  const rightLines = right.split("\n").slice(0, -1).map((l) => `${l}\n`);
  const sections = hunkText.split(/^(?=@@ )/m).filter((s) => s.startsWith("@@ "));
  assert.ok(sections.length > 0, "a non-empty diff must contain at least one hunk");
  for (const section of sections) {
    const header = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(section);
    assert.ok(header, `hunk header must parse: ${JSON.stringify(section)}`);
    const aStart = Number(header![1]);
    const aLen = header![2] === undefined ? 1 : Number(header![2]);
    const bStart = Number(header![3]);
    const bLen = header![4] === undefined ? 1 : Number(header![4]);
    const fromLeft: string[] = [];
    const fromRight: string[] = [];
    for (const line of section.split("\n").slice(1)) {
      if (line === "" || line === "\\ No newline at end of file") {
        continue;
      }
      const body = `${line.slice(1)}\n`;
      if (line.startsWith(" ")) {
        fromLeft.push(body);
        fromRight.push(body);
      } else if (line.startsWith("-")) {
        fromLeft.push(body);
      } else if (line.startsWith("+")) {
        fromRight.push(body);
      }
    }
    const context = `\nleft=${JSON.stringify(left)}\nright=${JSON.stringify(right)}\nhunk=${JSON.stringify(hunkText)}`;
    assert.equal(fromLeft.length, aLen, `hunk must list exactly the old lines it claims${context}`);
    assert.equal(fromRight.length, bLen, `hunk must list exactly the new lines it claims${context}`);
    assert.equal(
      fromLeft.join(""),
      leftLines.slice(aStart - 1, aStart - 1 + aLen).join(""),
      `hunk must reproduce the old side it points at${context}`,
    );
    assert.equal(
      fromRight.join(""),
      rightLines.slice(bStart - 1, bStart - 1 + bLen).join(""),
      `hunk must reproduce the new side it points at${context}`,
    );
  }
}

// A patch that lists plausible-looking hunks is worthless if it no longer
// describes the file. Group sliding rewrites which line sits in the run and
// which sits in the context, so this asserts the round trip directly over many
// seeded pairs rather than trusting the emitted text to look right.
describe("handrolled diff emits patches that describe both sides", () => {
  it("round-trips seeded scenarios back to the original content", () => {
    let seed = 0x5eed1;
    const rand = (): number => {
      seed = (seed * 1103515245 + 12345) & 0x7fffffff;
      return seed / 0x7fffffff;
    };
    const words = ["a", "b", "c", "x", "y", "", "  indented", "\ttabbed", "f() {", "}"];
    const pick = (): string => words[Math.floor(rand() * words.length)];

    for (let n = 0; n < 120; n += 1) {
      const baseLines = Array.from({ length: 1 + Math.floor(rand() * 8) }, pick);
      const changed = [...baseLines];
      const edits = 1 + Math.floor(rand() * 4);
      for (let e = 0; e < edits; e += 1) {
        const at = Math.floor(rand() * (changed.length + 1));
        const op = rand();
        if (op < 0.35 && changed.length > 1) {
          changed.splice(Math.min(at, changed.length - 1), 1);
        } else if (op < 0.7) {
          changed.splice(at, 0, pick());
        } else if (changed.length > 0) {
          changed[Math.min(at, changed.length - 1)] = pick();
        }
      }
      const left = baseLines.map((l) => `${l}\n`).join("");
      const right = changed.map((l) => `${l}\n`).join("");
      const hunk = hunkFor(left, right);
      if (hunk === "") {
        assert.equal(left, right, `an empty hunk must mean the sides are identical: ${JSON.stringify({ left, right })}`);
        continue;
      }
      assertHunksDescribe(hunk, left, right);
    }
  });
});

// Demoted from the live contract canary set. Each expectation was captured from
// real git and is asserted here without spawning it. The contract keeps only
// heading-cap, binary, and directory anti-drift arms.
const demotedContractFlat: Array<[string, string, string, string]> = [
  [
    "heading in a CRLF file",
    ["func", ...Array.from({ length: 12 }, (_, i) => `  pad${i}`), "  old"].map((l) => `${l}\r\n`).join(""),
    ["func", ...Array.from({ length: 12 }, (_, i) => `  pad${i}`), "  new"].map((l) => `${l}\r\n`).join(""),
    "@@ -11,4 +11,4 @@ func\n   pad9\r\n   pad10\r\n   pad11\r\n-  old\r\n+  new\r\n",
  ],
  [
    "single line replaced",
    "alpha\nbeta\ngamma\ndelta\nepsilon\n",
    "alpha\nbeta\nCHANGED\ndelta\nepsilon\n",
    "@@ -1,5 +1,5 @@\n alpha\n beta\n-gamma\n+CHANGED\n delta\n epsilon\n",
  ],
  [
    "trailing newline removed",
    "alpha\nbeta\ngamma\n",
    "alpha\nbeta\ngamma",
    "@@ -1,3 +1,3 @@\n alpha\n beta\n-gamma\n+gamma\n\\ No newline at end of file\n",
  ],
  [
    "empty file gains content",
    "",
    "one\ntwo\nthree\n",
    "@@ -0,0 +1,3 @@\n+one\n+two\n+three\n",
  ],
  [
    "two separated edits produce two hunks",
    Array.from({ length: 24 }, (_, i) => `line${i}`).join("\n") + "\n",
    Array.from({ length: 24 }, (_, i) => (i === 2 ? "EDITED-A" : i === 20 ? "EDITED-B" : `line${i}`)).join("\n") +
      "\n",
    "@@ -1,6 +1,6 @@\n line0\n line1\n-line2\n+EDITED-A\n line3\n line4\n line5\n@@ -18,7 +18,7 @@ line16\n line17\n line18\n line19\n-line20\n+EDITED-B\n line21\n line22\n line23\n",
  ],
];

describe("demoted contract flat cases stay on the captured git goldens", () => {
  for (const [name, left, right, expected] of demotedContractFlat) {
    it(name, () => {
      assertChunk(left, right, expected);
    });
  }
});
