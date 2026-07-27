// `sd diff` spawn economy: the per-target reads are batched, so the number of
// git invocations a diff costs is set by the number of distinct reads it makes,
// not by how many files are opened.
//
// Diff used to pay three spawns per target: a whole-repo staged-index probe, a
// base-blob read, and a HEAD-blob read. On a wide changelist that dominated
// wall time. These assertions pin the batched shape: run the same diff over a
// narrow and a wide changelist and require the invocation counts to match.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { testGitBackend } from "../support/testBackend.js";

function countCalls(calls: string[][], predicate: (args: string[]) => boolean): number {
  return calls.filter(predicate).length;
}

const isStagedProbe = (args: string[]): boolean =>
  args[0] === "diff" && args.includes("--cached") && args.includes("--name-only");
// Every shape a blob read can take, batched or not: the batched form resolves
// paths with ls-tree and reads content with cat-file, the per-path forms are
// `show HEAD:<path>` and `cat-file blob <sha>`. Counting all of them together
// is what makes the assertion sensitive to a revert back to per-path reads.
const isBlobRead = (args: string[]): boolean =>
  args[0] === "ls-tree" || args[0] === "show" || args[0] === "cat-file";

interface DiffShape {
  staged: number;
  blobReads: number;
  fileRecords: number;
}

async function diffCallShape(fileCount: number): Promise<DiffShape> {
  const seed: Array<[string, string, string]> = [];
  for (let i = 0; i < fileCount; i += 1) {
    seed.push([`f${i}.txt`, `base ${i}\n`, "c1"]);
  }
  const r = new TestRepo({ seed });
  try {
    const rels = seed.map(([rel]) => rel);
    const opened = await r.open("edit", rels);
    assert.equal(opened.status, 0, opened.stderr || opened.stdout);
    testGitBackend.drainCalls();
    const out = await r.runSdRaw(["diff"]);
    assert.equal(out.status, 0, out.stderr || out.stdout);
    const calls = testGitBackend.drainCalls();
    const payload = JSON.parse(out.stdout) as { data: Array<{ kind?: string }> };
    return {
      staged: countCalls(calls, isStagedProbe),
      blobReads: countCalls(calls, isBlobRead),
      fileRecords: payload.data.filter((d) => d.kind === "file").length,
    };
  } finally {
    r.destroy();
  }
}

describe("sd diff spawn economy", () => {
  it("costs the same git invocations for a wide changelist as for a narrow one", async () => {
    const narrow = await diffCallShape(1);
    const wide = await diffCallShape(8);

    // Both diffs really did cover every opened file, so the counts below are
    // being compared over genuinely different amounts of work.
    assert.equal(narrow.fileRecords, 1, "the narrow diff reports its single file");
    assert.equal(wide.fileRecords, 8, "the wide diff reports all eight files");

    assert.equal(
      wide.staged,
      narrow.staged,
      `the staged-index probe runs a fixed number of times (narrow ${narrow.staged}, wide ${wide.staged})`,
    );
    assert.equal(
      wide.blobReads,
      narrow.blobReads,
      `blob content is read in a fixed number of git invocations (narrow ${narrow.blobReads}, wide ${wide.blobReads})`,
    );
  });

  it("runs the staged-index probe once for a diff over many opened files", async () => {
    const wide = await diffCallShape(8);
    assert.equal(wide.staged, 1, "one staged-index probe serves every target");
  });
});
