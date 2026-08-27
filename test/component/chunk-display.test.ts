// opened/chunks display of per-chunk ownership: a chunk-split file shows which
// worktree lines each changelist owns. status deliberately stays lightweight.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";

interface FileRecord {
  kind?: string;
  path?: string;
  cl?: string;
  chunks?: string;
}

interface ChunkRecord {
  path?: string;
  cl?: string;
  worktreeStart?: number;
  worktreeLines?: number;
}

function openedFileRecords(stdout: string): FileRecord[] {
  const data = (/* SAFETY: asserted as { data: { changelists?: Array<{ cl: string; files?: FileRecord[] }> } }. */ JSON.parse(stdout) as { data: { changelists?: Array<{ cl: string; files?: FileRecord[] }> } }).data;
  return (data.changelists ?? []).flatMap((c) => (c.files ?? []).map((f) => ({ ...f, cl: c.cl })));
}

function statusFileRecords(stdout: string): FileRecord[] {
  return (/* SAFETY: asserted as { data: { files?: FileRecord[] } }. */ JSON.parse(stdout) as { data: { files?: FileRecord[] } }).data.files ?? [];
}

describe("chunk-display / opened shows per-chunk line ranges", () => {
  it("annotates each CL's entry with the worktree lines it owns", async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0); // B -> cl-a; D stays default

      const out = await r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      // cl-a owns the line-2 chunk; default owns the line-4 chunk.
      const files = openedFileRecords(out.stdout);
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === a)?.chunks, "2");
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === "default")?.chunks, "4");
    } finally {
      r.destroy();
    }
  });

  it("status omits line ranges to keep the local snapshot lightweight", async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      const out = await r.runSd(["status"]);
      assert.equal(out.status, 0, out.stderr);
      const files = statusFileRecords(out.stdout);
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === a)?.chunks, undefined);
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === "default")?.chunks, undefined);
    } finally {
      r.destroy();
    }
  });

  it("chunks shows the owned line ranges", async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      const out = await r.runSd(["chunks", "f.txt"]);
      assert.equal(out.status, 0, out.stderr);
      const chunks = (/* SAFETY: asserted as { data: ChunkRecord[] }. */ JSON.parse(out.stdout) as { data: ChunkRecord[] }).data;
      assert.ok(chunks.some((c) => c.path === "f.txt" && c.cl === a && c.worktreeStart === 2 && c.worktreeLines === 1));
      assert.ok(chunks.some((c) => c.path === "f.txt" && c.cl === "default" && c.worktreeStart === 4 && c.worktreeLines === 1));
    } finally {
      r.destroy();
    }
  });
});
