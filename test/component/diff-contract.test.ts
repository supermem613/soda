// Contract test that LOCKS the `sd diff` structured stream. The visual
// diff layer's entire input is this contract, so this test fails loudly if any
// field is renamed, dropped, retyped, or if an action stops emitting the agreed
// shape. soda is JSON-only: `sd diff` always carries the full machine bundle (a
// base-anchor `meta` record, per-file `file` tiles with visual-diff content, and
// per-chunk `chunk` ownership). Keep this in sync with the RenderedClDiff /
// ChunkView interfaces and docs/DIFF.md only by deliberate, reviewed change.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { isRuntimeString, runtimeTypeName } from "../../src/domain/runtime-type.js";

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
  type: string;
  ocd: string;
  depotSpec: string;
  baseRev: string | null;
  mappedSpec: string;
  orig?: DiffContent;
  changed?: DiffContent;
  oldContent: string | null;
  newContent: string | null;
  source: {
    kind: string;
    formatVersion: number;
    origin: string;
    producedAt: string;
  };
  readOnly: boolean;
  context: {
    recordIndex: number;
    workspacePath: string;
    depotPath: string;
    action: string;
    type: string;
  };
}

interface DiffContent {
  kind: "inline" | "bundleRef";
  content?: string;
  ref?: string;
  path: string;
  encoding: string;
  sha256: string;
  size: number;
}

const BASE_FILE_KEYS = [
  "kind",
  "path",
  "action",
  "oldPath",
  "newPath",
  "format",
  "additions",
  "deletions",
  "diff",
  "type",
  "ocd",
  "depotSpec",
  "baseRev",
  "mappedSpec",
  "oldContent",
  "newContent",
  "source",
  "readOnly",
  "context",
];
const GROUPED_FILE_KEYS = [...BASE_FILE_KEYS, "cl"];
const EDIT_FILE_KEYS = [...GROUPED_FILE_KEYS, "orig", "changed"];
const ADD_FILE_KEYS = [...GROUPED_FILE_KEYS, "changed"];
const DELETE_FILE_KEYS = [...GROUPED_FILE_KEYS, "orig"];
const EXPLICIT_EDIT_FILE_KEYS = [...BASE_FILE_KEYS, "orig", "changed"];

async function diffData(r: TestRepo, args: string[] = []): Promise<DiffRecord[]> {
  const out = await r.runSdRaw(["diff", ...args]);
  assert.equal(out.status, 0, out.stderr);
  const payload = /* SAFETY: asserted as { ok: boolean; command: string; data: DiffRecord[] }. */ JSON.parse(out.stdout) as { ok: boolean; command: string; data: DiffRecord[] };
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
  assert.equal(runtimeTypeName(rec.path), "string", "path is a string");
  assert.equal(runtimeTypeName(rec.action), "string", "action is a string");
  assert.equal(runtimeTypeName(rec.oldPath), "string", "oldPath is a string");
  assert.equal(runtimeTypeName(rec.newPath), "string", "newPath is a string");
  assert.equal(rec.format, "unified", "format is the unified literal");
  assert.equal(runtimeTypeName(rec.additions), "number", "additions is a number");
  assert.equal(runtimeTypeName(rec.deletions), "number", "deletions is a number");
  assert.equal(runtimeTypeName(rec.diff), "string", "diff is a string");
  assert.equal(runtimeTypeName(rec.type), "string", "type is a string");
  assert.equal(runtimeTypeName(rec.ocd), "string", "ocd is a string");
  assert.equal(runtimeTypeName(rec.depotSpec), "string", "depotSpec is a string");
  assert.equal(runtimeTypeName(rec.mappedSpec), "string", "mappedSpec is a string");
  assert.ok(rec.baseRev === null || isRuntimeString(rec.baseRev), "baseRev is nullable string");
  assert.ok(rec.oldContent === null || isRuntimeString(rec.oldContent), "oldContent is nullable string");
  assert.ok(rec.newContent === null || isRuntimeString(rec.newContent), "newContent is nullable string");
  assert.equal(rec.source.kind, "sd-diff", "source kind identifies sd diff");
  assert.equal(rec.source.formatVersion, 1, "source format version is locked");
  assert.equal(runtimeTypeName(rec.source.origin), "string", "source origin is a string");
  assert.equal(runtimeTypeName(rec.source.producedAt), "string", "source timestamp is a string");
  assert.equal(runtimeTypeName(rec.readOnly), "boolean", "readOnly is a boolean");
  assert.equal(runtimeTypeName(rec.context.recordIndex), "number", "context recordIndex is a number");
  assert.equal(runtimeTypeName(rec.context.workspacePath), "string", "context workspacePath is a string");
  assert.equal(runtimeTypeName(rec.context.depotPath), "string", "context depotPath is a string");
  assert.equal(runtimeTypeName(rec.context.action), "string", "context action is a string");
  assert.equal(runtimeTypeName(rec.context.type), "string", "context type is a string");
}

function assertContentTypes(content: DiffContent | undefined, label: string): void {
  assert.ok(content, `${label} content exists`);
  assert.ok(content.kind === "inline" || content.kind === "bundleRef", `${label} content kind is known`);
  if (content.kind === "inline") {
    assert.equal(runtimeTypeName(content.content), "string", `${label} inline content body is a string`);
  } else {
    assert.match(String(content.ref), /^content:/, `${label} bundle reference resolves from content storage`);
  }
  assert.equal(runtimeTypeName(content.path), "string", `${label} content path is a string`);
  assert.equal(runtimeTypeName(content.encoding), "string", `${label} content encoding is a string`);
  assert.equal(runtimeTypeName(content.sha256), "string", `${label} content sha is a string`);
  assert.equal(runtimeTypeName(content.size), "number", `${label} content size is a number`);
}

describe("diff contract / grouped file tiles", () => {
  it("an edit tile carries kind plus the nine grouped fields with correct types", async () => {
    const r = new TestRepo({ seed: [["a.txt", "one\ntwo\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "one\nTWO\n" });
      const rec = fileRecord(await diffData(r), "a.txt");

      assert.deepEqual(Object.keys(rec).sort(), EDIT_FILE_KEYS.sort(), "exactly the grouped edit file-tile fields");
      assertFieldTypes(rec);
      assertContentTypes(rec.orig, "orig");
      assertContentTypes(rec.changed, "changed");
      assert.equal(rec.action, "edit");
      assert.equal(runtimeTypeName(rec.cl), "string", "grouped diff tags each file with its CL");
      assert.match(rec.diff, /^@@ /, "edit diff is chunk-only unified text");
      assert.ok(rec.additions >= 1 && rec.deletions >= 1, "edit counts both sides");
    } finally {
      r.destroy();
    }
  });

  it("an add tile reports additions only", async () => {
    const r = new TestRepo({ seed: [["seed.txt", "x\n", "c1"]] });
    try {
      await r.open("add", ["new.txt"], { content: "alpha\nbeta\n" });
      const rec = fileRecord(await diffData(r), "new.txt");

      assert.deepEqual(Object.keys(rec).sort(), ADD_FILE_KEYS.sort());
      assertFieldTypes(rec);
      assertContentTypes(rec.changed, "changed");
      assert.equal(rec.action, "add");
      assert.ok(rec.additions >= 2, "add counts new lines");
      assert.equal(rec.deletions, 0, "add deletes nothing");
    } finally {
      r.destroy();
    }
  });

  it("a delete tile reports deletions only", async () => {
    const r = new TestRepo({ seed: [["gone.txt", "p\nq\nr\n", "c1"]] });
    try {
      await r.open("delete", ["gone.txt"]);
      const rec = fileRecord(await diffData(r), "gone.txt");

      assert.deepEqual(Object.keys(rec).sort(), DELETE_FILE_KEYS.sort());
      assertFieldTypes(rec);
      assertContentTypes(rec.orig, "orig");
      assert.equal(rec.action, "delete");
      assert.equal(rec.additions, 0, "delete adds nothing");
      assert.ok(rec.deletions >= 3, "delete counts removed lines");
    } finally {
      r.destroy();
    }
  });

  it("a binary edit keeps the field shape with zero line counts", async () => {
    const r = new TestRepo();
    try {
      r.writeBytes("b.bin", Buffer.from([0, 1, 2, 0, 255, 10]));
      r.runGit(["add", "b.bin"]);
      r.runGit(["commit", "-qm", "seed binary"]);
      r.writeBytes("b.bin", Buffer.from([0, 9, 9, 0, 254, 10, 7]));

      const rec = fileRecord(await diffData(r), "b.bin");
      assert.deepEqual(Object.keys(rec).sort(), EDIT_FILE_KEYS.sort());
      assertFieldTypes(rec);
      assertContentTypes(rec.orig, "orig");
      assertContentTypes(rec.changed, "changed");
      assert.equal(rec.action, "edit");
      assert.equal(rec.additions, 0, "binary has no line additions");
      assert.equal(rec.deletions, 0, "binary has no line deletions");
      assert.match(rec.diff, /Binary/i, "binary diff body announces a binary difference");
    } finally {
      r.destroy();
    }
  });

  it("multi-CL diff tags every tile with its owning CL", async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      await r.open("edit", ["a.txt"], { content: "A\n" });
      const cl = await r.newCl("side");
      await r.open("edit", ["b.txt"], { cl, content: "B\n" });

      const data = await diffData(r);
      assert.equal(fileRecord(data, "a.txt").cl, "default", "a.txt tagged default");
      assert.equal(fileRecord(data, "b.txt").cl, cl, "b.txt tagged its named CL");
    } finally {
      r.destroy();
    }
  });
});

describe("diff contract / explicit-file tiles", () => {
  it("an explicit-file tile omits the cl field but keeps the visual-diff bundle", async () => {
    const r = new TestRepo({ seed: [["a.txt", "one\n", "c1"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "ONE\n" });
      const rec = fileRecord(await diffData(r, ["a.txt"]), "a.txt");

      assert.deepEqual(Object.keys(rec).sort(), EXPLICIT_EDIT_FILE_KEYS.sort(), "explicit tile has no cl");
      assertFieldTypes(rec);
      assertContentTypes(rec.orig, "orig");
      assertContentTypes(rec.changed, "changed");
    } finally {
      r.destroy();
    }
  });
});
