// Contract test that LOCKS the `sd diff --json` record shape. The visual diff
// layer's entire input is this contract, so this test fails loudly if any of
// the nine fields is renamed, dropped, retyped, or if an action stops emitting
// the agreed shape. Keep it in sync with docs/GIT-COVERAGE.md and the
// RenderedClDiff interface only by deliberate, reviewed change.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface DiffRecord {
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

const GROUPED_KEYS = ["path", "action", "cl", "oldPath", "newPath", "format", "additions", "deletions", "diff"];

function diffData(r: TestRepo, args: string[] = []): DiffRecord[] {
  const out = r.runSdRaw(["diff", ...args]);
  assert.equal(out.status, 0, out.stderr);
  const payload = JSON.parse(out.stdout) as { ok: boolean; command: string; data: DiffRecord[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "diff");
  return payload.data;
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

describe("diff contract / grouped (default) shape", () => {
  it("an edit record carries exactly the nine grouped fields with correct types", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "one\ntwo\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"], { content: "one\nTWO\n" });
      const data = diffData(r);
      const rec = data.find((d) => d.path === "a.txt")!;
      assert.ok(rec, "a.txt diff record present");

      assert.deepEqual(Object.keys(rec).sort(), [...GROUPED_KEYS].sort(), "exactly the nine grouped fields");
      assertFieldTypes(rec);
      assert.equal(rec.action, "edit");
      assert.equal(typeof rec.cl, "string", "grouped diff tags each file with its CL");
      assert.match(rec.diff, /^@@ /, "edit diff is chunk-only unified text");
      assert.ok(rec.additions >= 1 && rec.deletions >= 1, "edit counts both sides");
    } finally {
      r.destroy();
    }
  });

  it("an add record reports additions only", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["seed.txt", "x\n", "c1"]] });
    try {
      r.open("add", ["new.txt"], { content: "alpha\nbeta\n" });
      const rec = diffData(r).find((d) => d.path === "new.txt")!;
      assert.ok(rec, "new.txt diff record present");

      assert.deepEqual(Object.keys(rec).sort(), [...GROUPED_KEYS].sort());
      assertFieldTypes(rec);
      assert.equal(rec.action, "add");
      assert.ok(rec.additions >= 2, "add counts new lines");
      assert.equal(rec.deletions, 0, "add deletes nothing");
    } finally {
      r.destroy();
    }
  });

  it("a delete record reports deletions only", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["gone.txt", "p\nq\nr\n", "c1"]] });
    try {
      r.open("delete", ["gone.txt"]);
      const rec = diffData(r).find((d) => d.path === "gone.txt")!;
      assert.ok(rec, "gone.txt diff record present");

      assert.deepEqual(Object.keys(rec).sort(), [...GROUPED_KEYS].sort());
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

      const rec = diffData(r).find((d) => d.path === "b.bin")!;
      assert.ok(rec, "b.bin diff record present");

      assert.deepEqual(Object.keys(rec).sort(), [...GROUPED_KEYS].sort());
      assertFieldTypes(rec);
      assert.equal(rec.action, "edit");
      assert.equal(rec.additions, 0, "binary has no line additions");
      assert.equal(rec.deletions, 0, "binary has no line deletions");
      assert.match(rec.diff, /Binary/i, "binary diff body announces a binary difference");
    } finally {
      r.destroy();
    }
  });

  it("multi-CL diff tags every record with its owning CL", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      r.open("edit", ["a.txt"], { content: "A\n" }); // default
      const cl = r.newCl("side");
      r.open("edit", ["b.txt"], { cl, content: "B\n" }); // named CL

      const data = diffData(r);
      const a = data.find((d) => d.path === "a.txt")!;
      const b = data.find((d) => d.path === "b.txt")!;
      assert.equal(a.cl, "default", "a.txt tagged default");
      assert.equal(b.cl, cl, "b.txt tagged its named CL");
    } finally {
      r.destroy();
    }
  });
});

describe("diff contract / explicit-file shape", () => {
  it("an explicit-file diff omits the cl field but keeps the other eight", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "one\n", "c1"]] });
    try {
      r.open("edit", ["a.txt"], { content: "ONE\n" });
      const rec = diffData(r, ["a.txt"]).find((d) => d.path === "a.txt")!;
      assert.ok(rec, "a.txt diff record present");

      const expected = GROUPED_KEYS.filter((k) => k !== "cl").sort();
      assert.deepEqual(Object.keys(rec).sort(), expected, "explicit diff has eight fields, no cl");
      assertFieldTypes(rec);
    } finally {
      r.destroy();
    }
  });
});
