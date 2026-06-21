// opened/status display of per-chunk ownership: a chunk-split file shows which
// worktree lines each changelist owns.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

const skipAll = !distAvailable();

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

function fileRecords(stdout: string): FileRecord[] {
  const payload = JSON.parse(stdout) as { data: FileRecord[] };
  return payload.data.filter((d) => d.kind === "file");
}

describe("chunk-display / opened shows per-chunk line ranges", () => {
  it("annotates each CL's entry with the worktree lines it owns", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = r.newCl("cl-a");
      assert.equal(r.runSd(["chunk", "-c", a, "f.txt:2-2"]).status, 0); // B -> cl-a; D stays default

      const out = r.runSd(["opened"]);
      assert.equal(out.status, 0, out.stderr);
      // cl-a owns the line-2 chunk; default owns the line-4 chunk.
      const files = fileRecords(out.stdout);
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === a)?.chunks, "2");
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === "default")?.chunks, "4");
    } finally {
      r.destroy();
    }
  });

  it("status shows the owned line ranges per changelist", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = r.newCl("cl-a");
      assert.equal(r.runSd(["chunk", "-c", a, "f.txt:2-2"]).status, 0);
      const out = r.runSd(["status"]);
      assert.equal(out.status, 0, out.stderr);
      const files = fileRecords(out.stdout);
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === a)?.chunks, "2");
      assert.equal(files.find((f) => f.path === "f.txt" && f.cl === "default")?.chunks, "4");
    } finally {
      r.destroy();
    }
  });

  it("chunks shows the owned line ranges", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\n");
      const a = r.newCl("cl-a");
      assert.equal(r.runSd(["chunk", "-c", a, "f.txt:2-2"]).status, 0);
      const out = r.runSd(["chunks", "f.txt"]);
      assert.equal(out.status, 0, out.stderr);
      const chunks = (JSON.parse(out.stdout) as { data: ChunkRecord[] }).data;
      assert.ok(chunks.some((c) => c.path === "f.txt" && c.cl === a && c.worktreeStart === 2 && c.worktreeLines === 1));
      assert.ok(chunks.some((c) => c.path === "f.txt" && c.cl === "default" && c.worktreeStart === 4 && c.worktreeLines === 1));
    } finally {
      r.destroy();
    }
  });
});
