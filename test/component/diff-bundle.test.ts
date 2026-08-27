// Component scenarios for the default `sd diff` machine bundle. soda is JSON-only:
// the structured default carries everything an agent or an offline vdiff needs
// in one read - a meta head anchor, per-file tiles, and per-chunk ownership.
// The per-field shapes are locked in diff-contract.test.ts; this file pins the
// bundle composition.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { resolveContentReferences } from "../../src/diff/bundleStore.js";
import { renderVdiffHtml } from "../../src/vdiff/html.js";
import type { JsonObject } from "../../src/domain/json.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

interface BundleRef {
  kind?: string;
  ref?: string;
  encoding?: string;
  sha256?: string;
  size?: number;
  path?: string;
}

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
  diff?: string;
  type?: string;
  orig?: BundleRef;
  changed?: BundleRef;
  source?: JsonObject;
  readOnly?: boolean;
  context?: JsonObject;
}

async function bundle(r: TestRepo): Promise<Rec[]> {
  const out = await r.runSdRaw(["diff"]);
  assert.equal(out.status, 0, out.stderr);
  const payload = /* SAFETY: asserted as { ok: boolean; command: string; data: Rec[] }. */ JSON.parse(out.stdout) as { ok: boolean; command: string; data: Rec[] };
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "diff");
  return payload.data;
}

describe("diff bundle / content references", () => {
  it("emits bundleRef records for large text content", async () => {
    const r = new TestRepo({ seed: [["large.txt", "seed\n" + "x".repeat(120000) + "\n", "seed"]] });
    try {
      await r.open("edit", ["large.txt"], { content: "seed\n" + "y".repeat(120000) + "\n" });

      const data = await bundle(r);
      const file = data.find((d) => d.kind === "file" && d.path === "large.txt");
      assert.ok(file, "large text file record is present");
      assert.equal(file.type, "text", "large text file is typed as text");
      assert.ok(file.orig, "large text content has an original bundle reference");
      assert.ok(file.changed, "large text content has a changed bundle reference");
      assert.equal(file.orig?.kind, "bundleRef", "orig uses bundleRef form");
      assert.equal(file.changed?.kind, "bundleRef", "changed uses bundleRef form");
      assert.match(String(file.orig?.ref), /^content:/, "orig reference resolves from content storage");
      assert.match(String(file.changed?.ref), /^content:/, "changed reference resolves from content storage");
      assert.equal(file.orig?.encoding, "utf8", "orig content reference is utf8 encoded");
      assert.equal(file.changed?.encoding, "utf8", "changed content reference is utf8 encoded");
      assert.equal(runtimeTypeName(file.orig?.size), "number", "orig bundleRef carries a byte size");
      assert.equal(runtimeTypeName(file.changed?.size), "number", "changed bundleRef carries a byte size");
    } finally {
      r.destroy();
    }
  });

  it("emits bundleRef records for binary content", async () => {
    const r = new TestRepo();
    try {
      r.writeBytes("bin.dat", Buffer.from([0, 1, 2, 3]));
      r.runGit(["add", "bin.dat"]);
      r.runGit(["commit", "-qm", "seed binary"]);
      r.writeBytes("bin.dat", Buffer.from([0, 1, 2, 3, 4, 5]));

      const data = await bundle(r);
      const file = data.find((d) => d.kind === "file" && d.path === "bin.dat");
      assert.ok(file, "binary file record is present");
      assert.equal(file.type, "binary", "binary file is typed as binary");
      assert.ok(file.orig, "binary content has an original bundle reference");
      assert.ok(file.changed, "binary content has a changed bundle reference");
      assert.equal(file.orig?.kind, "bundleRef", "orig uses bundleRef form");
      assert.equal(file.changed?.kind, "bundleRef", "changed uses bundleRef form");
      assert.match(String(file.orig?.ref), /^content:/, "orig reference resolves from content storage");
      assert.match(String(file.changed?.ref), /^content:/, "changed reference resolves from content storage");
      assert.equal(file.orig?.encoding, "base64", "orig content reference is base64 encoded");
      assert.equal(file.changed?.encoding, "base64", "changed content reference is base64 encoded");
      assert.equal(runtimeTypeName(file.orig?.sha256), "string", "orig bundleRef carries a sha256");
      assert.equal(runtimeTypeName(file.changed?.sha256), "string", "changed bundleRef carries a sha256");
    } finally {
      r.destroy();
    }
  });

  it("renders offline vdiff HTML from a captured bundle without source-repo access", async () => {
    const r = new TestRepo({ seed: [["large.txt", "seed\n" + "x".repeat(120000) + "\n", "seed"]] });
    const offlineDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-vdiff-offline-")));
    try {
      await r.open("edit", ["large.txt"], { content: "seed\n" + "y".repeat(120000) + "\n" });
      const diff = await r.runSdRaw(["diff"]);
      assert.equal(diff.status, 0, diff.stderr);

      const diffFile = path.join(offlineDir, "diff.json");
      const outFile = path.join(offlineDir, "offline.html");
      fs.writeFileSync(diffFile, diff.stdout);

      const payload = /* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(fs.readFileSync(diffFile, "utf8")) as { data: Array<JsonObject> };
      fs.writeFileSync(outFile, renderVdiffHtml(resolveContentReferences(payload.data)), "utf8");

      const html = fs.readFileSync(outFile, "utf8");
      assert.match(html, /data-sd-vdiff-data/);
      assert.match(html, /seed/);
      assert.match(html, /yyyyyyyy/);
      assert.match(html, /xxxxxxxx/);
    } finally {
      r.destroy();
      fs.rmSync(offlineDir, { recursive: true, force: true });
    }
  });
});

describe("diff bundle / JSON default", () => {
  it("carries a meta head record, per-file tiles, and per-chunk ownership in one stream", async () => {
    const r = new TestRepo({
      seed: [
        ["f.txt", "a\nb\nc\nd\ne\n", "c1"],
        ["gone.txt", "p\nq\n", "c2"],
      ],
    });
    try {
      await r.open("edit", ["f.txt"], { content: "a\nB\nc\nD\ne\n" }); // two chunks
      await r.open("add", ["new.txt"], { content: "alpha\nbeta\n" });
      await r.open("delete", ["gone.txt"]);
      const cl = await r.newCl("side");
      const assign = await r.runSd(["chunk", "-c", cl, "f.txt:4-4"]);
      assert.equal(assign.status, 0, assign.stderr);

      const data = await bundle(r);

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
      assert.equal(runtimeTypeName(chunks[0].headStart), "number", "chunk carries a HEAD anchor");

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

describe("diff bundle / JSON-only view carries patch text in file records", () => {
  it("sd diff keeps the patch inside the structured bundle", async () => {
    const r = new TestRepo({ seed: [["f.txt", "a\nb\nc\nd\ne\n", "c1"]] });
    try {
      await r.open("edit", ["f.txt"], { content: "a\nB\nc\nD\ne\n" });
      const cl = await r.newCl("side");
      await r.runSd(["chunk", "-c", cl, "f.txt:4-4"]);

      const json = await bundle(r);
      const file = json.find((d) => d.kind === "file" && d.path === "f.txt");
      assert.ok(file, "file record is present");
      assert.equal(file.format, "unified");
      assert.match(file.diff!, /^@@ /, "file record carries the unified patch");
      assert.ok(json.some((d) => d.kind === "meta"), "JSON carries the meta head record");
      assert.ok(json.some((d) => d.kind === "chunk"), "JSON carries chunk records");
    } finally {
      r.destroy();
    }
  });
});
