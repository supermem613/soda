// Differential parity: real git `diff --no-index` vs soda in-process diff.
// Bulk alignment/golden coverage lives in test/unit/diff-parity.test.ts (zero IO).
// This file keeps only unique real-git BOUNDARY arms — one spawn per distinct
// git behavior class. No DUPLICATE matrix.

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

// One case per unique real-git behavior class. Golden unit owns the rest.
const flatCases: ParityCase[] = [
  {
    name: "heading longer than git's 80 character cap",
    left: withHeading(HEADING_80, "  old", "\n"),
    right: withHeading(HEADING_80, "  new", "\n"),
  },
  {
    name: "heading in a CRLF file",
    left: withHeading("func", "  old", "\r\n"),
    right: withHeading("func", "  new", "\r\n"),
  },
  {
    name: "single line replaced",
    left: "alpha\nbeta\ngamma\ndelta\nepsilon\n",
    right: "alpha\nbeta\nCHANGED\ndelta\nepsilon\n",
  },
  {
    name: "trailing newline removed",
    left: "alpha\nbeta\ngamma\n",
    right: "alpha\nbeta\ngamma",
  },
  { name: "empty file gains content", left: "", right: "one\ntwo\nthree\n" },
  {
    name: "binary content differs",
    left: Buffer.from([0, 1, 2, 3, 0, 255]),
    right: Buffer.from([0, 9, 2, 3, 0, 254]),
  },
  {
    name: "two separated edits produce two hunks",
    left: Array.from({ length: 24 }, (_, i) => `line${i}`).join("\n") + "\n",
    right:
      Array.from({ length: 24 }, (_, i) => (i === 2 ? "EDITED-A" : i === 20 ? "EDITED-B" : `line${i}`)).join(
        "\n",
      ) + "\n",
  },
];

describe("in-process diff matches real git for the behaviors soda relies on", () => {
  // One home + one work dir for the whole flat matrix. Each case still pays
  // exactly one BOUNDARY git spawn; SETUP temp dirs are not re-created.
  it("matches git on each unique flat behavior class", async () => {
    const dir = mkTempDir("soda-diff-parity-");
    const home = mkTempDir("soda-diff-parity-home-");
    try {
      const leftPath = path.join(dir, "l");
      const rightPath = path.join(dir, "r");
      for (const testCase of flatCases) {
        fs.writeFileSync(leftPath, testCase.left);
        fs.writeFileSync(rightPath, testCase.right);
        const real = await runGit(
          ["diff", "--no-index", "--no-color", "--", leftPath, rightPath],
          dir,
          makeEnv(home),
        );
        const inProcess = diffNoIndex(["diff", "--no-index", "--no-color", "--", leftPath, rightPath]);
        assert.equal(
          chunkOnly(inProcess.stdout.toString("utf8")),
          chunkOnly(real.stdout),
          `hunk stream must match real git: ${testCase.name}`,
        );
        assert.equal(inProcess.status, real.status, `exit status must match real git: ${testCase.name}`);
      }
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});

// Directory form is what clDiff batches through. Full output (headers included).
describe("in-process directory diff matches real git", () => {
  interface TreeCase {
    name: string;
    left: Record<string, string | Buffer>;
    right: Record<string, string | Buffer>;
  }

  const trees: TreeCase[] = [
    {
      name: "nested paths and repeated basenames",
      left: {
        "0/src/a.txt": "one\ntwo\n",
        "1/deep/nested/b.txt": "alpha\n",
        "0/util.ts": "root original\n",
        "1/a/util.ts": "a original\n",
      },
      right: {
        "0/src/a.txt": "one\nTWO\n",
        "1/deep/nested/b.txt": "alpha\nbeta\n",
        "0/util.ts": "root edited\n",
        "1/a/util.ts": "a edited\n",
      },
    },
    {
      name: "binary nested",
      left: { "0/bin/blob.dat": Buffer.from([0, 1, 2, 0, 255]) },
      right: { "0/bin/blob.dat": Buffer.from([0, 9, 2, 0, 254]) },
    },
    {
      name: "path only on the right",
      left: { "0/keep.txt": "keep\n" },
      right: { "0/keep.txt": "keep\n", "1/added.txt": "brand new\n" },
    },
    {
      name: "path only on the left",
      left: { "0/keep.txt": "keep\n", "1/removed.txt": "going away\n" },
      right: { "0/keep.txt": "keep\n" },
    },
    {
      name: "empty against content",
      left: { "0/x.txt": "" },
      right: { "0/x.txt": "now has lines\n" },
    },
  ];

  function materialize(root: string, files: Record<string, string | Buffer>): void {
    for (const [rel, content] of Object.entries(files)) {
      const full = path.join(root, ...rel.split("/"));
      fs.mkdirSync(path.dirname(full), { recursive: true });
      fs.writeFileSync(full, content);
    }
  }

  it("matches git on each unique directory behavior class", async () => {
    const dir = mkTempDir("soda-dirdiff-parity-");
    const home = mkTempDir("soda-dirdiff-parity-home-");
    try {
      const leftRoot = path.join(dir, "base");
      const rightRoot = path.join(dir, "target");
      for (const tree of trees) {
        fs.rmSync(leftRoot, { recursive: true, force: true });
        fs.rmSync(rightRoot, { recursive: true, force: true });
        fs.mkdirSync(leftRoot, { recursive: true });
        fs.mkdirSync(rightRoot, { recursive: true });
        materialize(leftRoot, tree.left);
        materialize(rightRoot, tree.right);
        const real = await runGit(
          ["diff", "--no-index", "--no-color", "--", leftRoot, rightRoot],
          dir,
          makeEnv(home),
        );
        const inProcess = diffNoIndex(["diff", "--no-index", "--no-color", "--", leftRoot, rightRoot]);
        assert.equal(
          inProcess.stdout.toString("utf8"),
          real.stdout,
          `directory diff must match real git in full: ${tree.name}`,
        );
        assert.equal(inProcess.status, real.status, `exit status must match real git: ${tree.name}`);
      }
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});
