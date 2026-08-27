// `sd diff` renders opened files through a batched `diff --no-index` call and
// splits that combined patch back into per-file records. This component card
// keeps the production scenario on MemoryPal after the real-git boundary moved
// to test/contracts/git/diff-noindex-parity.test.ts.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { TestRepo } from "./harness.js";
import { testGitBackend } from "../support/testBackend.js";

interface DiffRecord {
  kind?: string;
  path?: string;
  action?: string;
  cl?: string;
  diff?: string;
  oldPath?: string;
  newPath?: string;
  format?: string;
}

const NESTED_PATHS = [
  "a/util.ts",
  "b/deep/util.ts",
  "c/deeper/still/util.ts",
  "root.ts",
] as const;

const WIDE_PATHS = [
  "pkg0/mod0.txt",
  "pkg1/mod1.txt",
  "pkg2/mod2.txt",
  "pkg3/mod3.txt",
  "pkg0/mod4.txt",
  "pkg1/mod5.txt",
  "pkg2/mod6.txt",
  "pkg3/mod7.txt",
  "pkg0/mod8.txt",
  "pkg1/mod9.txt",
  "pkg2/mod10.txt",
  "pkg3/mod11.txt",
] as const;

const LARGE_PATH = "big/data.txt";
const SMALL_PATH = "small.txt";
const DIFF_BATCHED_ATTRIBUTION_PATHS = [
  ...NESTED_PATHS,
  ...WIDE_PATHS,
  LARGE_PATH,
  SMALL_PATH,
] as const;

function fileRecords(stdout: string): Map<string, DiffRecord> {
  const payload = /* SAFETY: asserted as { ok: boolean; command: string; data: DiffRecord[] }. */ JSON.parse(stdout) as { ok: boolean; command: string; data: DiffRecord[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "diff");
  const byPath = new Map<string, DiffRecord>();
  for (const record of payload.data) {
    if (record.kind === "file" && record.path) {
      byPath.set(record.path, record);
    }
  }
  return byPath;
}

function assertRelativePathMetadata(record: DiffRecord, rel: string): void {
  assert.equal(record.path, rel, `${rel} path metadata stays repo-relative`);
  assert.equal(record.oldPath, rel, `${rel} old path metadata stays repo-relative`);
  assert.equal(record.newPath, rel, `${rel} new path metadata stays repo-relative`);
  assert.equal(record.action, "edit", `${rel} remains an edit record`);
  assert.equal(record.cl, "default", `${rel} remains in the default changelist`);
  assert.equal(record.format, "unified", `${rel} remains a unified diff`);
}

function diffNoIndexCalls(calls: string[][]): string[][] {
  return calls.filter((args) => args[0] === "diff" && args.includes("--no-index"));
}

describe("sd diff batched attribution under MemoryPal", () => {
  it("keeps nested paths, a wide changelist and a large file apart in one batch", async () => {
    const r = new TestRepo({ autoInit: false });
    try {
      const lines = 40000;
      const body = Array.from({ length: lines }, (_, i) => `line ${i}`).join("\n");

      for (const [i, rel] of NESTED_PATHS.entries()) {
        r.writeFile(rel, `original ${i}\nshared\n`);
      }
      for (const [i, rel] of WIDE_PATHS.entries()) {
        r.writeFile(rel, `line one ${i}\nline two\nline three\n`);
      }
      r.writeFile(LARGE_PATH, `${body}\n`);
      r.writeFile(SMALL_PATH, "small\n");
      assert.equal(r.runGit(["add", "."]).status, 0);
      assert.equal(r.runGit(["commit", "-qm", "seed"]).status, 0);
      assert.equal((await r.runSd(["init"])).status, 0);

      for (const [i, rel] of NESTED_PATHS.entries()) {
        r.writeFile(rel, `edited ${i}\nshared\n`);
      }
      for (const [i, rel] of WIDE_PATHS.entries()) {
        r.writeFile(rel, `line one ${i}\nline two CHANGED ${i}\nline three\n`);
      }
      r.writeFile(LARGE_PATH, `${body.replace(`line ${lines / 2}`, "line CHANGED HERE")}\n`);
      r.writeFile(SMALL_PATH, "small edited\n");

      const assign = await r.runSd(["assign", "-c", "default", ...DIFF_BATCHED_ATTRIBUTION_PATHS]);
      assert.equal(assign.status, 0, assign.stderr || assign.stdout);

      testGitBackend.drainCalls();
      const out = await r.runSdRaw(["diff"]);
      assert.equal(out.status, 0, out.stderr || out.stdout);
      const calls = testGitBackend.drainCalls();
      const records = fileRecords(out.stdout);
      assert.equal(records.size, DIFF_BATCHED_ATTRIBUTION_PATHS.length, "every opened file has a diff record");

      for (const [i, rel] of NESTED_PATHS.entries()) {
        const record = records.get(rel);
        assert.ok(record, `a record exists for ${rel}`);
        assertRelativePathMetadata(record, rel);
        assert.match(record.diff ?? "", new RegExp(`^\\+edited ${i}$`, "m"), `${rel} carries its own added line`);
        assert.match(record.diff ?? "", new RegExp(`^-original ${i}$`, "m"), `${rel} carries its own removed line`);
      }

      for (const [i, rel] of WIDE_PATHS.entries()) {
        const record = records.get(rel);
        assert.ok(record, `a record exists for ${rel}`);
        assertRelativePathMetadata(record, rel);
        const diff = record.diff ?? "";
        assert.match(diff, new RegExp(`^\\+line two CHANGED ${i}$`, "m"), `${rel} carries its own change`);
        const strayMarkers = [...diff.matchAll(/^\+line two CHANGED (\d+)$/gm)].map((match) => Number(match[1]));
        assert.deepEqual(strayMarkers, [i], `${rel} carries only its own change marker`);
      }

      const large = records.get(LARGE_PATH);
      assert.ok(large, `a record exists for ${LARGE_PATH}`);
      assertRelativePathMetadata(large, LARGE_PATH);
      assert.match(large.diff ?? "", /^\+line CHANGED HERE$/m, "the large file diffs");
      assert.match(large.diff ?? "", /^-line 20000$/m, "the large file removes the replaced line");

      const small = records.get(SMALL_PATH);
      assert.ok(small, `a record exists for ${SMALL_PATH}`);
      assertRelativePathMetadata(small, SMALL_PATH);
      assert.match(small.diff ?? "", /^\+small edited$/m, "its neighbour still diffs");

      assert.equal(diffNoIndexCalls(calls).length, 1, "one diff --no-index backend call renders the batch");
    } finally {
      r.destroy();
    }
  });
});
