// Contract test that LOCKS the default `sd diff` structured stream. The visual
// diff layer's entire input is this contract, so this test fails loudly if any
// field is renamed, dropped, retyped, or if an action stops emitting the agreed
// shape. soda is JSON-first: the structured default carries the full machine
// bundle (a base-anchor `meta` record, per-file `file` tiles, and per-chunk
// `chunk` ownership). The human `--text` view stays the lean patch and is
// covered in diff-bundle.test.ts. Keep this in sync with the RenderedClDiff /
// ChunkView interfaces and docs/DIFF.md only by deliberate, reviewed change.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface DiffRecord {
  kind?: string;
  path: string;
  action: string;
  cl?: string;
  oldPath: string;
  newPath: string;
  format: string;
  additions: number;
  deletions: number;
  diff: string;
}

// A grouped file tile carries kind + the nine diff fields.
const FILE_KEYS = ["kind", "path", "action", "cl", "oldPath", "newPath", "format", "additions", "deletions", "diff"];

function diffData(r: TestRepo, args: string[] = []): DiffRecord[] {
  const out = r.runSdRaw(["diff", ...args]);
  assert.equal(out.status, 0, out.stderr);
  const payload = JSON.parse(out.stdout) as { ok: boolean; command: string; data: DiffRecord[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "diff");
  return payload.data;
}

function fileRecord(data: DiffRecord[], path: string): DiffRecord {
  const rec = data.find((d) => d.kind === "file" && d.path === path)!;
  assert.ok(rec, `file record for ${path} present`);
  return rec;
}

function assertFieldTypes(rec: DiffRecord): void {
  assert.equal(typeof rec.path, "string", "path is a string");
  assert.equal(typeof rec.action, "string", "action is a string");
  assert.equal(typeof rec.oldPath, "string", "oldPath is a string");
  assert.equal(typeof rec.newPath, "string", "newPath is a string");
  assert.equal(rec.format, "unified", "format is the unified literal");
  assert.equal(typeof rec.additions, "number", "additions is a number");
  assert.equal(typeof rec.deletions, "number", "deletions is a number");
  assert.equal(typeof rec.diff, "string", "diff is a string");
}

describe("diff contract / grouped file tiles", () => {
  it("an edit tile carries kind plus the nine grouped fields with correct types", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "one\ntwo\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"], { content: "one\nTWO\n" });
      const rec = fileRecord(diffData(r), "a.txt");

      assert.deepEqual(Object.keys(rec).sort(), [...FILE_KEYS].sort(), "exactly kind + nine fields");
      assertFieldTypes(rec);
      assert.equal(rec.action, "edit");
      assert.equal(typeof rec.cl, "string", "grouped diff tags each file with its CL");
      assert.match(rec.diff, /^@@ /, "edit diff is chunk-only unified text");
      assert.ok(rec.additions >= 1 && rec.deletions >= 1, "edit counts both sides");
    } finally {
      r.destroy();
    }
  });

  it("an add tile reports additions only", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["seed.txt", "x\n", "c1"]] });
    try {
      r.open("add", ["new.txt"], { content: "alpha\nbeta\n" });
      const rec = fileRecord(diffData(r), "new.txt");

      assert.deepEqual(Object.keys(rec).sort(), [...FILE_KEYS].sort());
      assertFieldTypes(rec);
      assert.equal(rec.action, "add");
      assert.ok(rec.additions >= 2, "add counts new lines");
      assert.equal(rec.deletions, 0, "add deletes nothing");
    } finally {
      r.destroy();
    }
  });

  it("a delete tile reports deletions only", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["gone.txt", "p\nq\nr\n", "c1"]] });
    try {
      r.open("delete", ["gone.txt"]);
      const rec = fileRecord(diffData(r), "gone.txt");

      assert.deepEqual(Object.keys(rec).sort(), [...FILE_KEYS].sort());
      assertFieldTypes(rec);
      assert.equal(rec.action, "delete");
      assert.equal(rec.additions, 0, "delete adds nothing");
      assert.ok(rec.deletions >= 3, "delete counts removed lines");
    } finally {
      r.destroy();
    }
  });

  it("a binary edit keeps the field shape with zero line counts", { skip: skipAll }, () => {
    const r = new TestRepo();
    try {
      r.writeBytes("b.bin", Buffer.from([0, 1, 2, 0, 255, 10]));
      r.runGit(["add", "b.bin"]);
      r.runGit(["commit", "-qm", "seed binary"]);
      r.writeBytes("b.bin", Buffer.from([0, 9, 9, 0, 254, 10, 7]));

      const rec = fileRecord(diffData(r), "b.bin");
      assert.deepEqual(Object.keys(rec).sort(), [...FILE_KEYS].sort());
      assertFieldTypes(rec);
      assert.equal(rec.action, "edit");
      assert.equal(rec.additions, 0, "binary has no line additions");
      assert.equal(rec.deletions, 0, "binary has no line deletions");
      assert.match(rec.diff, /Binary/i, "binary diff body announces a binary difference");
    } finally {
      r.destroy();
    }
  });

  it("multi-CL diff tags every tile with its owning CL", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      r.open("edit", ["a.txt"], { content: "A\n" });
      const cl = r.newCl("side");
      r.open("edit", ["b.txt"], { cl, content: "B\n" });

      const data = diffData(r);
      assert.equal(fileRecord(data, "a.txt").cl, "default", "a.txt tagged default");
      assert.equal(fileRecord(data, "b.txt").cl, cl, "b.txt tagged its named CL");
    } finally {
      r.destroy();
    }
  });
});

describe("diff contract / explicit-file tiles", () => {
  it("an explicit-file tile omits the cl field but keeps kind and the other eight", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "one\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"], { content: "ONE\n" });
      const rec = fileRecord(diffData(r, ["a.txt"]), "a.txt");

      const expected = FILE_KEYS.filter((k) => k !== "cl").sort();
      assert.deepEqual(Object.keys(rec).sort(), expected, "explicit tile has kind + eight fields, no cl");
      assertFieldTypes(rec);
    } finally {
      r.destroy();
    }
  });
});
