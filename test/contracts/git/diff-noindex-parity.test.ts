// Differential parity between real git `diff --no-index` and soda's in-process
// diff (src/git/diff.ts), which the memory PAL renders every component-test
// diff with.
//
// test/unit/diff-parity.test.ts is a GOLDEN test: it locks the in-process hunk
// stream against hardcoded expectations and deliberately spawns nothing. That
// proves stability, not agreement with git. This file is the missing half: it
// runs real git and requires byte-identical hunk streams for the behaviors
// soda depends on.
//
// Known and measured divergence, deliberately not asserted here: where an edit
// admits several equally valid alignments, git's xdiff slides change groups
// differently than the in-process Myers implementation. A 500-case fuzz put
// that at 9.2% of random cases. Every case below is chosen to have one
// unambiguous alignment, so a failure here is a real regression rather than a
// heuristic difference.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";

import { diffNoIndex } from "../../../src/git/diff.js";
import { makeEnv, mkTempDir, runGit } from "./real-interop.js";

/** Everything from the first `@@` on, which is the part soda emits. */
function chunkOnly(text: string): string {
  const at = text.search(/^@@ /m);
  return at === -1 ? "" : text.slice(at);
}

const HEADING_80 = `f${"x".repeat(120)}`;
const INDENTED = Array.from({ length: 12 }, (_, i) => `  pad${i}`);

function withHeading(heading: string, last: string, eol: string): string {
  return [heading, ...INDENTED, last].map((line) => line + eol).join("");
}

interface ParityCase {
  name: string;
  left: string | Buffer;
  right: string | Buffer;
}

const cases: ParityCase[] = [
  {
    name: "heading longer than git's 80 character cap",
    left: withHeading(HEADING_80, "  old", "\n"),
    right: withHeading(HEADING_80, "  new", "\n"),
  },
  {
    name: "heading carrying trailing spaces",
    left: withHeading("func   ", "  old", "\n"),
    right: withHeading("func   ", "  new", "\n"),
  },
  {
    name: "heading in a CRLF file",
    left: withHeading("func", "  old", "\r\n"),
    right: withHeading("func", "  new", "\r\n"),
  },
  {
    name: "heading with trailing spaces in a CRLF file",
    left: withHeading("func\t", "  old", "\r\n"),
    right: withHeading("func\t", "  new", "\r\n"),
  },
  {
    name: "single line replaced",
    left: "alpha\nbeta\ngamma\ndelta\nepsilon\n",
    right: "alpha\nbeta\nCHANGED\ndelta\nepsilon\n",
  },
  {
    name: "line appended without a trailing newline",
    left: "alpha\nbeta\ngamma\n",
    right: "alpha\nbeta\ngamma\ndelta",
  },
  {
    name: "trailing newline removed",
    left: "alpha\nbeta\ngamma\n",
    right: "alpha\nbeta\ngamma",
  },
  {
    name: "trailing newline added",
    left: "alpha\nbeta\ngamma",
    right: "alpha\nbeta\ngamma\n",
  },
  { name: "empty file gains content", left: "", right: "one\ntwo\nthree\n" },
  { name: "content emptied", left: "one\ntwo\nthree\n", right: "" },
  { name: "identical files", left: "same\ncontent\n", right: "same\ncontent\n" },
  {
    name: "two separated edits produce two hunks",
    left: Array.from({ length: 24 }, (_, i) => `line${i}`).join("\n") + "\n",
    right: Array.from({ length: 24 }, (_, i) => (i === 2 ? "EDITED-A" : i === 20 ? "EDITED-B" : `line${i}`)).join("\n") + "\n",
  },
  {
    name: "unicode content",
    left: "caf\u00e9\n\u4e2d\u6587\u884c\nalpha\n",
    right: "caf\u00e9\n\u4e2d\u6587\u5217\nalpha\n",
  },
  {
    name: "binary content differs",
    left: Buffer.from([0, 1, 2, 3, 0, 255]),
    right: Buffer.from([0, 9, 2, 3, 0, 254]),
  },
  // One live sample per group-compaction behavior. The bulk of that coverage
  // lives in the zero-IO golden test; these keep it anchored to real git.
  {
    name: "a replaced line keeps its deletion and insertion adjacent",
    left: "b\nc\n",
    right: "c\nc\n",
  },
  {
    name: "adjacent deletions merge into one group",
    left: "\tt\na\na\n",
    right: "a\n",
  },
  {
    name: "each side compacts independently",
    left: "  ret\nx\n",
    right: "y\n  ret\n  ret\n",
  },
  {
    name: "heading capped in bytes by a multi-byte character",
    left: [`describe("preResolveChunks \u2014 classify a conflict against the chunk cache", () => {`, ...INDENTED, "  old"].map((l) => `${l}\n`).join(""),
    right: [`describe("preResolveChunks \u2014 classify a conflict against the chunk cache", () => {`, ...INDENTED, "  new"].map((l) => `${l}\n`).join(""),
  },
  {
    name: "heading whose 80th byte is a blank",
    left: ["export function catFileFiltered(sha: string, repoRelPath: string, cwd: string): GitResult {", ...INDENTED, "  old"].map((l) => `${l}\n`).join(""),
    right: ["export function catFileFiltered(sha: string, repoRelPath: string, cwd: string): GitResult {", ...INDENTED, "  new"].map((l) => `${l}\n`).join(""),
  },
];

describe("in-process diff matches real git for the behaviors soda relies on", () => {
  for (const testCase of cases) {
    it(`matches git: ${testCase.name}`, async () => {
      const dir = mkTempDir("soda-diff-parity-");
      const home = mkTempDir("soda-diff-parity-home-");
      try {
        const leftPath = path.join(dir, "l");
        const rightPath = path.join(dir, "r");
        fs.writeFileSync(leftPath, testCase.left);
        fs.writeFileSync(rightPath, testCase.right);

        const real = await runGit(["diff", "--no-index", "--no-color", "--", leftPath, rightPath], dir, makeEnv(home));
        const inProcess = diffNoIndex(["diff", "--no-index", "--no-color", "--", leftPath, rightPath]);

        assert.equal(
          chunkOnly(inProcess.stdout.toString("utf8")),
          chunkOnly(real.stdout),
          "in-process hunk stream must match real git byte for byte",
        );
        assert.equal(inProcess.status, real.status, "exit status must match real git");
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });
  }
});
