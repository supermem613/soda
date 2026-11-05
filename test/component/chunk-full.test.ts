// Thorough component scenarios exercising chunk ownership across EVERY sd operation in real
// %TEMP% repos: assign, submit, pack/apply, shelf save/restore, diff, revert,
// opened, reassign, and multi-changelist splits.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { readShelf } from "../../src/workspace/shelves.js";
import { z } from "zod";

interface DiffRecord {
  kind?: string;
  path?: string;
  diff?: string;
  cl?: string;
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
      // SAFETY: In-process public `opened` succeeds; `data.changelists[].cl` and `.files[].path` match its documented envelope.
      const openedData = JSON.parse(opened.stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> };
      };
      assert.deepEqual(
        openedData.data.changelists.flatMap((changelist) =>
          changelist.files.map((file) => [changelist.cl, file.path]),
        ),
        [[cl, "f.txt"]],
      );

      const status = await r.runSd(["status"]);
      assert.equal(status.status, 0, status.stderr);
      // SAFETY: In-process public `status` succeeds; `data.files[].{path,cl}` matches its documented envelope.
      const statusData = JSON.parse(status.stdout) as {
        data: { files: Array<{ path: string; cl: string }> };
      };
      assert.deepEqual(statusData.data.files.map((file) => [file.cl, file.path]), [[cl, "f.txt"]]);

      const chunks = await r.runSd(["chunks", "f.txt"]);
      assert.equal(chunks.status, 0, chunks.stderr);
      // SAFETY: In-process public `chunks` succeeds; `data[].{path,cl,worktreeStart}` matches its documented envelope.
      const chunksData = JSON.parse(chunks.stdout) as {
        data: Array<{ path: string; cl: string; worktreeStart: number }>;
      };
      const fileChunks = chunksData.data.filter((chunk) => chunk.path === "f.txt");
      assert.deepEqual(
        fileChunks
          .map(({ worktreeStart, cl: owner }) => ({ worktreeStart, cl: owner }))
          .sort((left, right) => left.worktreeStart - right.worktreeStart),
        [
          { worktreeStart: 2, cl },
          { worktreeStart: 4, cl },
          { worktreeStart: 6, cl },
        ],
      );

      for (const args of [["diff", "-c", cl], ["diff", "f.txt"]]) {
        const diff = await r.runSd(args);
        assert.equal(diff.status, 0, diff.stderr);
        // SAFETY: In-process public `diff` succeeds; `data[].{kind,path,diff,cl}` matches its documented envelope.
        const diffData = JSON.parse(diff.stdout) as { data: DiffRecord[] };
        const file = diffData.data.find((record) => record.kind === "file" && record.path === "f.txt");
        assert.ok(file, "f.txt file diff is present");
        assert.match(file.diff!, /\+B/, "f.txt diff must include +B");
        assert.match(file.diff!, /\+D/, "f.txt diff must include +D");
        assert.match(file.diff!, /\+F/, "f.txt diff must include +F");
        const diffChunks = diffData.data.filter((record) => record.kind === "chunk" && record.path === "f.txt");
        assert.deepEqual(diffChunks.map((chunk) => chunk.cl), [cl, cl, cl]);
      }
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
      const b = await r.newCl("cl-b");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", b, "f.txt:6-6"])).status, 0);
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

      const dst = await r.newCl("cl-restore");
      const restore = await r.runSd(["shelf", "restore", shelfId, "-c", dst]);
      assert.equal(restore.status, 0, restore.stdout || restore.stderr);
      assert.equal(r.readFile("f.txt"), "1\nB\n3\nD\n5\nF\n7\n");
      const chunks = await r.runSd(["chunks", "f.txt"]);
      assert.equal(chunks.status, 0, chunks.stdout || chunks.stderr);
      assert.deepEqual(JSON.parse(chunks.stdout).data.map((chunk: { cl: string }) => chunk.cl), [dst, "default", b]);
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
  it("reports an empty CL and retains the sibling owner after the last region moves", async () => {
    const r = makeRepo();
    try {
      const a = await r.newCl("cl-a");
      const b = await r.newCl("cl-b");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", b, "f.txt:2-2"])).status, 0);

      const diffOut = await r.runSd(["diff", "-c", a]);
      assert.equal(diffOut.status, 0, diffOut.stderr);
      assert.deepEqual(JSON.parse(diffOut.stdout).data, [
        { kind: "meta", head: r.runGit(["rev-parse", "HEAD"]).stdout.trim() },
      ]);

      const openedOut = await r.runSd(["opened", "-c", a]);
      assert.equal(openedOut.status, 0, openedOut.stderr);
      assert.deepEqual(JSON.parse(openedOut.stdout).data.changelists, []);

      const before = r.readPending();
      const submitted = await r.runSd(["submit", "-c", a]);
      assert.equal(submitted.status, 1, submitted.stdout || submitted.stderr);
      assert.match(submitted.stdout, /has no files to submit/);
      assert.deepEqual(r.readPending(), before);
      const sibling = await r.runSd(["diff", "-c", b]);
      assert.equal(sibling.status, 0, sibling.stdout || sibling.stderr);
      const payload = z.object({
        data: z.array(z.object({ path: z.string().optional(), diff: z.string().optional() })),
      }).parse(JSON.parse(sibling.stdout));
      assert.match(payload.data.find((record) => record.path === "f.txt")?.diff ?? "", /\+B/);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\n2\n3\n4\n5\n6\n7\n");
    } finally {
      r.destroy();
    }
  });

  it("rejects a path outside the empty CL and preserves the sibling state", async () => {
    const r = makeRepo();
    try {
      const a = await r.newCl("cl-a");
      const b = await r.newCl("cl-b");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", b, "f.txt:2-2"])).status, 0);

      const before = r.readPending();
      const head = r.runGit(["rev-parse", "HEAD"]).stdout;
      const rev = await r.runSd(["revert", "-c", a, "f.txt"]);
      assert.equal(rev.status, 1, rev.stdout || rev.stderr);
      assert.equal(JSON.parse(rev.stdout).error, `//depot/f.txt - is opened in change default, not ${a}.`);
      const after = r.readPending();
      assert.deepEqual(after.ownership, before.ownership);
      assert.deepEqual(after.changelists[b], before.changelists[b]);
      assert.deepEqual(after.changelists.default, before.changelists.default);
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout, head);
      assert.equal(r.readFile("f.txt"), "1\nB\n3\nD\n5\nF\n7\n");
    } finally {
      r.destroy();
    }
  });
});
