// AUDIT KEEP_REAL_GIT: in-process diff oracle must match real git byte-for-byte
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
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "../dsl/manifest.js";
import { runManifestContract } from "../dsl/runtime.js";

const diffManifest = validateContractManifest(
  JSON.parse(
    fs.readFileSync(
      new URL("../dsl/manifests/m04-basic-c.manifest.json", import.meta.url),
      "utf8",
    ),
  ) as ContractManifest,
);
const diffContractCandidate = diffManifest.contracts.find(
  (contract) => contract.id === "diff-noindex-parity",
);
if (!diffContractCandidate) {
  throw new Error("manifest contract diff-noindex-parity is required");
}
const diffContract: ContractManifestContract = diffContractCandidate;

function contractForFixture(fixtureId: string): ContractManifestContract {
  const steps = diffContract.steps.filter((step) => step.fixtureId === fixtureId);
  if (steps.length !== 4) {
    throw new Error(`manifest fixture ${fixtureId} must contain exactly four steps`);
  }
  return {
    id: diffContract.id,
    source: diffContract.source,
    steps,
  };
}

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
  fixtureId: string;
  left: string | Buffer;
  right: string | Buffer;
}

const cases: ParityCase[] = [
  {
    name: "heading longer than git's 80 character cap",
    fixtureId: "diff-flat-heading-long",
    left: withHeading(HEADING_80, "  old", "\n"),
    right: withHeading(HEADING_80, "  new", "\n"),
  },
  {
    name: "heading carrying trailing spaces",
    fixtureId: "diff-flat-heading-spaces",
    left: withHeading("func   ", "  old", "\n"),
    right: withHeading("func   ", "  new", "\n"),
  },
  {
    name: "heading in a CRLF file",
    fixtureId: "diff-flat-heading-crlf",
    left: withHeading("func", "  old", "\r\n"),
    right: withHeading("func", "  new", "\r\n"),
  },
  {
    name: "heading with trailing spaces in a CRLF file",
    fixtureId: "diff-flat-heading-tab-crlf",
    left: withHeading("func\t", "  old", "\r\n"),
    right: withHeading("func\t", "  new", "\r\n"),
  },
  {
    name: "single line replaced",
    fixtureId: "diff-flat-single-replacement",
    left: "alpha\nbeta\ngamma\ndelta\nepsilon\n",
    right: "alpha\nbeta\nCHANGED\ndelta\nepsilon\n",
  },
  {
    name: "line appended without a trailing newline",
    fixtureId: "diff-flat-appended-no-newline",
    left: "alpha\nbeta\ngamma\n",
    right: "alpha\nbeta\ngamma\ndelta",
  },
  {
    name: "trailing newline removed",
    fixtureId: "diff-flat-newline-removed",
    left: "alpha\nbeta\ngamma\n",
    right: "alpha\nbeta\ngamma",
  },
  {
    name: "trailing newline added",
    fixtureId: "diff-flat-newline-added",
    left: "alpha\nbeta\ngamma",
    right: "alpha\nbeta\ngamma\n",
  },
  { name: "empty file gains content", fixtureId: "diff-flat-empty-gains", left: "", right: "one\ntwo\nthree\n" },
  { name: "content emptied", fixtureId: "diff-flat-content-emptied", left: "one\ntwo\nthree\n", right: "" },
  { name: "identical files", fixtureId: "diff-flat-identical", left: "same\ncontent\n", right: "same\ncontent\n" },
  {
    name: "two separated edits produce two hunks",
    fixtureId: "diff-flat-separated-edits",
    left: Array.from({ length: 24 }, (_, i) => `line${i}`).join("\n") + "\n",
    right: Array.from({ length: 24 }, (_, i) => (i === 2 ? "EDITED-A" : i === 20 ? "EDITED-B" : `line${i}`)).join("\n") + "\n",
  },
  {
    name: "unicode content",
    fixtureId: "diff-flat-unicode",
    left: "caf\u00e9\n\u4e2d\u6587\u884c\nalpha\n",
    right: "caf\u00e9\n\u4e2d\u6587\u5217\nalpha\n",
  },
  {
    name: "binary content differs",
    fixtureId: "diff-flat-binary",
    left: Buffer.from([0, 1, 2, 3, 0, 255]),
    right: Buffer.from([0, 9, 2, 3, 0, 254]),
  },
  // One live sample per group-compaction behavior. The bulk of that coverage
  // lives in the zero-IO golden test; these keep it anchored to real git.
  {
    name: "a replaced line keeps its deletion and insertion adjacent",
    fixtureId: "diff-flat-replaced-adjacent",
    left: "b\nc\n",
    right: "c\nc\n",
  },
  {
    name: "adjacent deletions merge into one group",
    fixtureId: "diff-flat-adjacent-deletions",
    left: "\tt\na\na\n",
    right: "a\n",
  },
  {
    name: "each side compacts independently",
    fixtureId: "diff-flat-independent-compaction",
    left: "  ret\nx\n",
    right: "y\n  ret\n  ret\n",
  },
  {
    name: "heading capped in bytes by a multi-byte character",
    fixtureId: "diff-flat-heading-multibyte",
    left: [`describe("preResolveChunks \u2014 classify a conflict against the chunk cache", () => {`, ...INDENTED, "  old"].map((l) => `${l}\n`).join(""),
    right: [`describe("preResolveChunks \u2014 classify a conflict against the chunk cache", () => {`, ...INDENTED, "  new"].map((l) => `${l}\n`).join(""),
  },
  {
    name: "heading whose 80th byte is a blank",
    fixtureId: "diff-flat-heading-blank",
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
        const contract = contractForFixture(testCase.fixtureId);
        const [setupStep, gitStep, productStep, observationStep] = contract.steps;
        let real!: Awaited<ReturnType<typeof runGit>>;
        let inProcess!: ReturnType<typeof diffNoIndex>;

        await runManifestContract(
          contract,
          {
            [setupStep.id]: () => {
              fs.writeFileSync(leftPath, testCase.left);
              fs.writeFileSync(rightPath, testCase.right);
            },
            [gitStep.id]: async () => {
              real = await runGit(["diff", "--no-index", "--no-color", "--", leftPath, rightPath], dir, makeEnv(home));
            },
            [productStep.id]: () => {
              inProcess = diffNoIndex(["diff", "--no-index", "--no-color", "--", leftPath, rightPath]);
            },
            [observationStep.id]: () => {
              assert.equal(
                chunkOnly(inProcess.stdout.toString("utf8")),
                chunkOnly(real.stdout),
                "in-process hunk stream must match real git byte for byte",
              );
              assert.equal(inProcess.status, real.status, "exit status must match real git");
            },
          },
          { reviewer: "semantic-review" },
        );
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });
  }
});

// The directory form is what clDiff batches through, and it is compared here on
// its FULL output rather than the hunk stream, because the parts chunkOnly
// discards are exactly where it used to drift: the `index` line, the file mode
// lines, and the /dev/null naming for a path present on only one side.
describe("in-process directory diff matches real git", () => {
  interface TreeCase {
    name: string;
    fixtureId: string;
    left: Record<string, string | Buffer>;
    right: Record<string, string | Buffer>;
  }

  const trees: TreeCase[] = [
    {
      name: "nested paths preserve a line-count append and repeated util.ts basenames across target depths",
      fixtureId: "diff-dir-nested",
      left: {
        "0/src/a.txt": "one\ntwo\n",
        "1/deep/nested/b.txt": "alpha\n",
        "0/util.ts": "root original\n",
        "1/a/util.ts": "a original\n",
        "2/b/deep/util.ts": "b original\n",
        "3/c/deeper/still/util.ts": "c original\n",
      },
      right: {
        "0/src/a.txt": "one\nTWO\n",
        "1/deep/nested/b.txt": "alpha\nbeta\n",
        "0/util.ts": "root edited\n",
        "1/a/util.ts": "a edited\n",
        "2/b/deep/util.ts": "b edited\n",
        "3/c/deeper/still/util.ts": "c edited\n",
      },
    },
    {
      name: "a pair that is identical emits nothing",
      fixtureId: "diff-dir-identical",
      left: { "0/same.txt": "same\n" },
      right: { "0/same.txt": "same\n" },
    },
    {
      name: "binary content nested in a subdirectory",
      fixtureId: "diff-dir-binary",
      left: { "0/bin/blob.dat": Buffer.from([0, 1, 2, 0, 255]) },
      right: { "0/bin/blob.dat": Buffer.from([0, 9, 2, 0, 254]) },
    },
    {
      name: "a path present only on the right",
      fixtureId: "diff-dir-right-only",
      left: { "0/keep.txt": "keep\n" },
      right: { "0/keep.txt": "keep\n", "1/added.txt": "brand new\n" },
    },
    {
      name: "a path present only on the left",
      fixtureId: "diff-dir-left-only",
      left: { "0/keep.txt": "keep\n", "1/removed.txt": "going away\n" },
      right: { "0/keep.txt": "keep\n" },
    },
    {
      name: "empty file against content",
      fixtureId: "diff-dir-empty-against-content",
      left: { "0/x.txt": "" },
      right: { "0/x.txt": "now has lines\n" },
    },
    {
      name: "a directory sorts before a sibling file of the same stem",
      fixtureId: "diff-dir-sibling-order",
      left: { "a.txt": "one\n", "a/b.txt": "two\n" },
      right: { "a.txt": "ONE\n", "a/b.txt": "TWO\n" },
    },
    {
      name: "an empty file present on only one side still gets a section",
      fixtureId: "diff-dir-empty-added",
      left: { "0/keep.txt": "keep\n" },
      right: { "0/keep.txt": "keep\n", "1/blank.txt": "" },
    },
    {
      name: "an empty file removed from one side still gets a section",
      fixtureId: "diff-dir-empty-removed",
      left: { "0/keep.txt": "keep\n", "1/blank.txt": "" },
      right: { "0/keep.txt": "keep\n" },
    },
  ];

  function materialize(root: string, files: Record<string, string | Buffer>): void {
    for (const [rel, content] of Object.entries(files)) {
      const full = path.join(root, ...rel.split("/"));
      fs.mkdirSync(path.dirname(full), { recursive: true });
      fs.writeFileSync(full, content);
    }
  }

  for (const tree of trees) {
    it(`matches git: ${tree.name}`, async () => {
      const dir = mkTempDir("soda-dirdiff-parity-");
      const home = mkTempDir("soda-dirdiff-parity-home-");
      try {
        const leftRoot = path.join(dir, "base");
        const rightRoot = path.join(dir, "target");
        const contract = contractForFixture(tree.fixtureId);
        const [setupStep, gitStep, productStep, observationStep] = contract.steps;
        let real!: Awaited<ReturnType<typeof runGit>>;
        let inProcess!: ReturnType<typeof diffNoIndex>;

        await runManifestContract(
          contract,
          {
            [setupStep.id]: () => {
              fs.mkdirSync(leftRoot, { recursive: true });
              fs.mkdirSync(rightRoot, { recursive: true });
              materialize(leftRoot, tree.left);
              materialize(rightRoot, tree.right);
            },
            [gitStep.id]: async () => {
              real = await runGit(["diff", "--no-index", "--no-color", "--", leftRoot, rightRoot], dir, makeEnv(home));
            },
            [productStep.id]: () => {
              inProcess = diffNoIndex(["diff", "--no-index", "--no-color", "--", leftRoot, rightRoot]);
            },
            [observationStep.id]: () => {
              assert.equal(
                inProcess.stdout.toString("utf8"),
                real.stdout,
                "in-process directory diff must match real git in full, headers included",
              );
              assert.equal(inProcess.status, real.status, "exit status must match real git");
            },
          },
          { reviewer: "semantic-review" },
        );
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
        fs.rmSync(home, { recursive: true, force: true });
      }
    });
  }
});
