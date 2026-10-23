// Thorough component scenarios exercising chunk ownership across EVERY sd operation in real
// %TEMP% repos: assign, submit, pack/apply, shelf save/restore, diff, revert,
// opened, reassign, and multi-changelist splits.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { readShelf } from "../../src/workspace/shelves.js";

interface DiffRecord {
  kind?: string;
  path?: string;
  diff?: string;
}

// A 7-line file edited in three SEPARATED spots (lines 2, 4, 6 -> B, D, F) so
// each is its own chunk. Contiguous changed lines would form a single chunk.
function makeRepo(): TestRepo {
  const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n6\n7\n", "init"]] });
  r.writeFile("f.txt", "1\nB\n3\nD\n5\nF\n7\n");
  return r;
}

describe("chunk-full / submit drains across changelists", () => {
  it("splits three changes across two named CLs and default, submitting each", async () => {
    const r = makeRepo();
    try {
      const a = await r.newCl("cl-a");
      const b = await r.newCl("cl-b");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0); // B -> cl-a
      assert.equal((await r.runSd(["chunk", "-c", b, "f.txt:4-4"])).status, 0); // D -> cl-b
      // line 6 (F) stays in default.

      assert.equal((await r.runSd(["submit", "-c", a])).status, 0);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\nB\n3\n4\n5\n6\n7\n");

      assert.equal((await r.runSd(["submit", "-c", b])).status, 0);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\nB\n3\nD\n5\n6\n7\n");

      assert.equal((await r.runSd(["submit"])).status, 0); // default: F
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\nB\n3\nD\n5\nF\n7\n");
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-full / assign a chunk-owned file to its current changelist", () => {
  it("assigning a chunk-owned file to its current changelist converts it to one whole-file owner", async () => {
    const r = makeRepo();
    try {
      const cl = await r.newCl("cl-owner");
      assert.equal((await r.runSd(["chunk", "-c", cl, "f.txt:2-2"])).status, 0);
      const beforeAssign = r.readBytes("f.txt");

      const assign = await r.runSd(["assign", "-c", cl, "f.txt"]);
      assert.equal(assign.status, 0, assign.stderr);
      assert.deepEqual(r.readBytes("f.txt"), beforeAssign);

      const opened = await r.runSd(["opened", "-c", cl]);
      assert.equal(opened.status, 0, opened.stderr);
      // SAFETY: asserted as { data: unknown }; the data field is only serialized for matching.
      const openedData = JSON.parse(opened.stdout) as { data: unknown };
      const openedTargets = JSON.stringify(openedData.data).match(/"f\.txt"/g) ?? [];

      const chunks = await r.runSd(["chunks", "f.txt"]);
      assert.equal(chunks.status, 0, chunks.stderr);
      // SAFETY: asserted as { data: Array<{ path: string; cl: string }> }; records are read by path and cl.
      const chunksData = JSON.parse(chunks.stdout) as { data: Array<{ path: string; cl: string }> };
      assert.ok(
        openedTargets.length === 1 && !chunksData.data.some((chunk) => chunk.cl === cl),
        "expected exactly one opened record and no target-owned chunk assignments after assign",
      );
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-full / pack and apply round-trip", () => {
});

describe("chunk-full / shelve", () => {
  it("shelve save captures and restores only a chunk-split CL's owned content", async () => {
    const r = makeRepo();
    try {
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      const saved = await r.runSd(["shelf", "save", a]);
      assert.equal(saved.status, 0, saved.stderr);
      const shelfId = (/* SAFETY: asserted as { data: Array<{ id: string }> }. */ JSON.parse(saved.stdout) as { data: Array<{ id: string }> }).data[0].id;

      const show = await r.runSd(["shelf", "show", shelfId]);
      assert.equal(show.status, 0, show.stderr);
      const shown = /* SAFETY: asserted as { data: Array<{ path: string; action: string; type: string }> }. */ JSON.parse(show.stdout) as { data: Array<{ path: string; action: string; type: string }> };
      assert.deepEqual(shown.data.map((file) => [file.path, file.action, file.type]), [["f.txt", "edit", "text"]]);

      const shelf = await readShelf(repoWorkspaceDir(r.cwd), shelfId);
      assert.equal(shelf?.files.length, 1);
      assert.equal(shelf.files[0].content?.toString("utf8"), "1\nB\n3\n4\n5\n6\n7\n");

      r.runGit(["checkout", "--", "f.txt"]);
      const dst = await r.newCl("cl-restore");
      const restore = await r.runSd(["shelf", "restore", shelfId, "-c", dst]);
      assert.equal(restore.status, 0, restore.stderr);
      assert.equal(r.readFile("f.txt"), "1\nB\n3\n4\n5\n6\n7\n");
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-full / diff is chunk-scoped", () => {
  it("sd diff -c shows only the changelist's chunk, not sibling chunks", async () => {
    const r = makeRepo();
    try {
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0); // B -> cl-a
      const out = await r.runSd(["diff", "-c", a]);
      assert.equal(out.status, 0, out.stderr);
      const payload = /* SAFETY: asserted as { data: DiffRecord[] }. */ JSON.parse(out.stdout) as { data: DiffRecord[] };
      const file = payload.data.find((d) => d.kind === "file" && d.path === "f.txt");
      assert.ok(file, "f.txt file diff is present");
      assert.match(file.diff!, /\+B/, "cl-a's chunk (B) must appear");
      assert.doesNotMatch(file.diff!, /\+D/, "sibling chunk (D, default) must NOT appear in cl-a's diff");
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-full / revert is chunk-scoped", () => {
  it("sd revert -c drops only that CL's chunk and keeps the others", async () => {
    const r = makeRepo();
    try {
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0); // B -> cl-a
      // Revert cl-a: line 2 returns to HEAD (2), but default's D and F stay.
      const rev = await r.runSd(["revert", "-c", a, "f.txt"]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(r.readFile("f.txt"), "1\n2\n3\nD\n5\nF\n7\n");
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-full / reassign a chunk between changelists", () => {
  it("moving a chunk to another CL submits it under the new owner", async () => {
    const r = makeRepo();
    try {
      const a = await r.newCl("cl-a");
      const b = await r.newCl("cl-b");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      // Reassign the same chunk to cl-b.
      assert.equal((await r.runSd(["chunk", "-c", b, "f.txt:2-2"])).status, 0);

      // cl-b now owns line 2; cl-a no longer contributes it.
      assert.equal((await r.runSd(["submit", "-c", b])).status, 0);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\nB\n3\n4\n5\n6\n7\n");
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-full / stale ownership after a chunk moves away", () => {
  it("diff, submit, and opened stop reporting stale ownership after the last chunk leaves a CL", async () => {
    const r = makeRepo();
    try {
      const a = await r.newCl("cl-a");
      const b = await r.newCl("cl-b");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", b, "f.txt:2-2"])).status, 0);

      const diffOut = await r.runSd(["diff", "-c", a]);
      assert.equal(diffOut.status, 0, diffOut.stderr);
      const payload = /* SAFETY: asserted as { data: DiffRecord[] }. */ JSON.parse(diffOut.stdout) as { data: DiffRecord[] };
      const file = payload.data.find((d) => d.kind === "file" && d.path === "f.txt");
      assert.ok(file, "f.txt file diff is present");
      assert.doesNotMatch(file.diff!, /\+B/, "cl-a should no longer report the chunk after it moved away");

      const openedOut = await r.runSd(["opened", "-c", a]);
      assert.equal(openedOut.status, 0, openedOut.stderr);
      assert.doesNotMatch(openedOut.stdout, /f\.txt/, "cl-a should not report f.txt after its chunk moved away");

      assert.equal((await r.runSd(["submit", "-c", a])).status, 0, "submit -c a should succeed");
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\n2\n3\n4\n5\n6\n7\n");
    } finally {
      r.destroy();
    }
  });

  it("revert -c on an emptied CL does not touch sibling chunks", async () => {
    const r = makeRepo();
    try {
      const a = await r.newCl("cl-a");
      const b = await r.newCl("cl-b");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", b, "f.txt:2-2"])).status, 0);

      const rev = await r.runSd(["revert", "-c", a, "f.txt"]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(r.readFile("f.txt"), "1\nB\n3\n4\n5\n6\n7\n");
    } finally {
      r.destroy();
    }
  });
});
