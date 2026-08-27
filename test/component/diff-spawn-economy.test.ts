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
// The rendered patch is read through `diff --no-index`. This used to be one
// invocation per opened file; it is now one per batch. Counting it guards
// against the batching silently falling back to per-file, which produces
// correct output at the old cost and so is invisible to a content assertion.
const isPatchRead = (args: string[]): boolean => args[0] === "diff" && args.includes("--no-index");

interface DiffCall {
  staged: number;
  blobReads: number;
  patchReads: number;
  fileRecords: number;
}

async function diffCallRecord(fileCount: number): Promise<DiffCall> {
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
    const payload = /* SAFETY: asserted as { data: Array<{ kind?: string }> }. */ JSON.parse(out.stdout) as { data: Array<{ kind?: string }> };
    return {
      staged: countCalls(calls, isStagedProbe),
      blobReads: countCalls(calls, isBlobRead),
      patchReads: countCalls(calls, isPatchRead),
      fileRecords: payload.data.filter((d) => d.kind === "file").length,
    };
  } finally {
    r.destroy();
  }
}

describe("sd diff spawn economy", () => {
  it("costs the same git invocations for a wide changelist as for a narrow one", async () => {
    const narrow = await diffCallRecord(1);
    const wide = await diffCallRecord(8);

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
    assert.equal(
      wide.patchReads,
      narrow.patchReads,
      `patches are read in a fixed number of git invocations (narrow ${narrow.patchReads}, wide ${wide.patchReads})`,
    );
  });

  it("reads every patch of a wide changelist from a single invocation", async () => {
    const wide = await diffCallRecord(8);
    assert.equal(wide.patchReads, 1, "one diff --no-index serves every target");
  });

  it("runs the staged-index probe once for a diff over many opened files", async () => {
    const wide = await diffCallRecord(8);
    assert.equal(wide.staged, 1, "one staged-index probe serves every target");
  });
});
