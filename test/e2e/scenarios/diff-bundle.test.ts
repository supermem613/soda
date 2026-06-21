// E2E scenarios for the default `sd diff` machine bundle. soda is JSON-first:
// the structured default carries everything an agent or an offline vdiff needs
// in one read - a meta head anchor, per-file tiles, and per-chunk ownership -
// while the human `--text` view stays the lean patch. The per-field shapes are
// locked in diff-contract.test.ts; this file pins the bundle composition and
// the text/JSON split.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

interface Rec {
  kind?: string;
  path?: string;
  action?: string;
  cl?: string;
  format?: string;
  head?: string;
  worktreeStart?: number;
  worktreeLines?: number;
  headStart?: number;
  cl_?: string;
}

function bundle(r: TestRepo): Rec[] {
  const out = r.runSdRaw(["diff"]);
  assert.equal(out.status, 0, out.stderr);
  const payload = JSON.parse(out.stdout) as { ok: boolean; command: string; data: Rec[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "diff");
  return payload.data;
}

describe("diff bundle / JSON default", () => {
  it("carries a meta head record, per-file tiles, and per-chunk ownership in one stream", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["f.txt", "a\nb\nc\nd\ne\n", "c1"],
        ["gone.txt", "p\nq\n", "c2"],
      ],
    });
    try {
      r.open("edit", ["f.txt"], { content: "a\nB\nc\nD\ne\n" }); // two chunks
      r.open("add", ["new.txt"], { content: "alpha\nbeta\n" });
      r.open("delete", ["gone.txt"]);
      const cl = r.newCl("side");
      const assign = r.runSd(["chunk", "-c", cl, "f.txt:4-4"]);
      assert.equal(assign.status, 0, assign.stderr);

      const data = bundle(r);

      const meta = data.find((d) => d.kind === "meta");
      assert.ok(meta, "a meta record is present");
      assert.match(String(meta!.head), /^[0-9a-f]{40}$/, "meta.head is the full HEAD sha");

      const files = data.filter((d) => d.kind === "file");
      const paths = new Set(files.map((f) => f.path));
      assert.ok(paths.has("f.txt") && paths.has("new.txt") && paths.has("gone.txt"), "edit/add/delete tiles present");
      assert.equal(files.find((f) => f.path === "new.txt")!.action, "add");
      assert.equal(files.find((f) => f.path === "gone.txt")!.action, "delete");

      const chunks = data.filter((d) => d.kind === "chunk" && d.path === "f.txt");
      assert.equal(chunks.length, 2, "two chunk records for the split file");
      assert.equal(chunks.find((c) => c.worktreeStart === 2)!.cl, "default", "line-2 chunk -> default");
      assert.equal(chunks.find((c) => c.worktreeStart === 4)!.cl, cl, "line-4 chunk -> named CL");
      assert.equal(typeof chunks[0].headStart, "number", "chunk carries a HEAD anchor");

      // add/delete are whole-file tiles with no sub-file chunk records.
      assert.equal(data.filter((d) => d.kind === "chunk" && d.path === "new.txt").length, 0);
      assert.equal(data.filter((d) => d.kind === "chunk" && d.path === "gone.txt").length, 0);

      // Changelist overlay derivable from the stream alone (offline).
      const cls = new Set(files.map((f) => f.cl));
      assert.ok(cls.has("default") && cls.has(cl), "working-set overlay covers every CL");
    } finally {
      r.destroy();
    }
  });
});

describe("diff bundle / text view stays lean", () => {
  it("the --text diff shows the patch but no meta or chunk-ownership records", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["f.txt", "a\nb\nc\nd\ne\n", "c1"]] });
    try {
      r.open("edit", ["f.txt"], { content: "a\nB\nc\nD\ne\n" });
      const cl = r.newCl("side");
      r.runSd(["chunk", "-c", cl, "f.txt:4-4"]);

      // runSd appends --text by default: the human view.
      const text = r.runSd(["diff"]);
      assert.equal(text.status, 0, text.stderr);
      assert.match(text.stdout, /^@@ |\n@@ /, "text view still shows the unified patch");
      assert.doesNotMatch(text.stdout, /^head [0-9a-f]{40}$/m, "no meta head record in text");
      assert.doesNotMatch(text.stdout, /:\d+(-\d+)? - change /, "no chunk-ownership records in text");

      // The same scenario in JSON does carry chunk ownership.
      const json = bundle(r);
      assert.ok(json.some((d) => d.kind === "chunk"), "JSON default carries chunk records");
    } finally {
      r.destroy();
    }
  });
});
