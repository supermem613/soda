// Remaining chunk gaps: unassign back to default, pure-deletion chunks, and a
// ownership continuity through re-edits.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { fs } from "../../src/platform/hostFs.js";
import { buildContext } from "../../src/context.js";
import { handleVdiffAction } from "../../src/commands/vdiff.js";
import { readRecords } from "../../src/journal/log.js";
import { journalDir } from "../../src/journal/paths.js";
import { readArchive } from "../../src/pack/zip.js";

describe("chunk-extra / unresolved ownership containment", () => {
  for (const operation of ["revert", "shelf", "pack", "submit", "materialize"] as const) {
    it(`refuses cross-owner ambiguous ${operation} and preserves sibling/default edits`, async () => {
      const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n6\n7\n", "init"]] });
      try {
        r.writeFile("f.txt", "1\nB\n3\nD\n5\nF\n7\n");
        const a = await r.newCl("stale");
        const b = await r.newCl("live");
        assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
        assert.equal((await r.runSd(["chunk", "-c", b, "f.txt:4-4"])).status, 0);
        r.writeFile("f.txt", "1\nX\n5\nF\n7\n");
        const before = r.readPending();
        const head = r.runGit(["rev-parse", "HEAD"]).stdout;
        const args = operation === "revert" ? ["revert", "-c", a, "-a"]
          : operation === "shelf" ? ["shelf", "save", a]
          : operation === "pack" ? ["pack", a, "-o", r.abs("stale.dpk")]
          : operation === "materialize" ? ["materialize", "f.txt", "-c", a]
          : ["submit", "-c", a];
        const out = await r.runSd(args);
        const payload = JSON.parse(out.stdout);
        assert.deepEqual({
          status: out.status,
          code: payload.detail?.code,
          journalCode: readRecords(journalDir(r.workspaceRepoDir())).find((record) => record.type === "end")?.error?.code,
          bytes: r.readFile("f.txt"),
          pending: r.readPending(),
          head: r.runGit(["rev-parse", "HEAD"]).stdout,
        }, {
          status: 1,
          code: "OWNERSHIP_UNRESOLVED",
          journalCode: "OWNERSHIP_UNRESOLVED",
          bytes: "1\nX\n5\nF\n7\n",
          pending: before,
          head,
        });
        assert.match(payload.hint, /Explicit whole-file 'sd assign'.*takes all edits, including other changelists' edits/);
      } finally {
        r.destroy();
      }
    });
  }

  it("packs the complete ambiguous union without changing source claims", async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n6\n7\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\nD\n5\nF\n7\n");
      const a = await r.newCl("first");
      const b = await r.newCl("second");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", b, "f.txt:4-4"])).status, 0);
      const work = "1\nX\n5\nF\n7\n";
      r.writeFile("f.txt", work);
      const before = r.readPending();
      const head = r.runGit(["rev-parse", "HEAD"]).stdout;
      const output = r.abs("union.dpk");
      const packed = await r.runSd(["pack", "-a", "-o", output]);
      assert.equal(packed.status, 0, packed.stdout || packed.stderr);
      const entries = await readArchive(output);
      assert.deepEqual(
        [...entries].filter(([name]) => name.endsWith("_changed")).map(([, bytes]) => bytes.toString("utf8")),
        [work],
      );
      assert.deepEqual({ pending: r.readPending(), work: r.readFile("f.txt"), head: r.runGit(["rev-parse", "HEAD"]).stdout },
        { pending: before, work, head });
    } finally {
      r.destroy();
    }
  });

  it("preflights all revert targets before restoring any file", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "init"], ["z.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      const cl = await r.newCl("mixed");
      assert.equal((await r.open("edit", ["a.txt"], { cl, content: "keep me\n" })).status, 0);
      const sibling = await r.newCl("sibling");
      r.writeFile("z.txt", "1\nB\n3\nD\n5\n");
      assert.equal((await r.runSd(["chunk", "-c", cl, "z.txt:2-2"])).status, 0);
      assert.equal((await r.runSd(["chunk", "-c", sibling, "z.txt:4-4"])).status, 0);
      r.writeFile("z.txt", "1\nX\n5\n");
      const out = await r.runSd(["revert", "-c", cl, "-a"]);
      assert.deepEqual({
        code: JSON.parse(out.stdout).detail?.code,
        first: r.readFile("a.txt"),
        last: r.readFile("z.txt"),
      }, { code: "OWNERSHIP_UNRESOLVED", first: "keep me\n", last: "1\nX\n5\n" });
    } finally {
      r.destroy();
    }
  });

  it("rejects binary range assignment before recording ownership", async () => {
    const r = new TestRepo({ seed: [["f.bin", "\0a\nkeep\nc\n", "init"], ["anchor.txt", "base\n", "init"]] });
    try {
      r.writeFile("f.bin", "\0A\nkeep\nC\n");
      const cl = await r.newCl("binary");
      assert.equal((await r.open("edit", ["anchor.txt"], { cl, content: "keep\n" })).status, 0);
      const before = r.readPending();
      const out = await r.runSd(["chunk", "-c", cl, "f.bin:1-1"]);
      assert.deepEqual({
        status: out.status,
        code: JSON.parse(out.stdout).detail?.code,
        pending: r.readPending(),
        bytes: fs.readFileSync(r.abs("f.bin")),
      }, {
        status: 1,
        code: "CHUNK_UNSUPPORTED_FILE",
        pending: before,
        bytes: Buffer.from("\0A\nkeep\nC\n"),
      });
    } finally {
      r.destroy();
    }
  });

  for (const kind of ["binary", "binary-base", "symlink", "add", "delete"] as const) {
    it(`rejects CLI and vdiff range actions for ${kind} files`, async () => {
      const r = new TestRepo({ seed: [["f.txt", kind === "binary-base" ? "\0a\nkeep\nc\n" : "a\nkeep\nc\n", "init"], ["target.txt", "A\nkeep\nC\n", "init"]] });
      try {
        if (kind === "symlink") {
          fs.rmSync(r.abs("f.txt"));
          r.mkSymlink("f.txt", "target.txt");
        } else if (kind === "add") {
          r.writeFile("added.txt", "A\nkeep\nC\n");
        } else if (kind === "delete") {
          fs.rmSync(r.abs("f.txt"));
        } else if (kind === "binary-base") {
          r.writeFile("f.txt", "A\nkeep\nC\n");
        } else {
          r.writeFile("f.txt", "\0A\nkeep\nC\n");
        }
        const cl = await r.newCl("unsupported");
        assert.equal((await r.open("edit", ["target.txt"], { cl, content: "anchor\n" })).status, 0);
        const ctx = await buildContext({ cwd: r.cwd, globals: { workingDir: r.cwd } });
        const before = r.readPending();
        const file = kind === "add" ? "added.txt" : "f.txt";
        const out = await r.runSd(["chunk", "-c", cl, `${file}:1-1`]);
        assert.deepEqual({ status: out.status, code: JSON.parse(out.stdout).detail?.code, pending: r.readPending() }, {
          status: 1, code: "CHUNK_UNSUPPORTED_FILE", pending: before,
        });
        await assert.rejects(
          handleVdiffAction(ctx, { action: "chunk", cl, file, line: 1 }, async () => []),
          { name: "SodaError", code: "CHUNK_UNSUPPORTED_FILE", exitCode: 1 },
        );
        assert.deepEqual(r.readPending(), before);
      } finally {
        r.destroy();
      }
    });
  }
});

describe("chunk-extra / unassign a chunk back to default", () => {
  it("sd chunk -d returns the chunk to default", async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\n4\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      const un = await r.runSd(["chunk", "-d", "f.txt:2-2"]);
      assert.equal(un.status, 0, un.stderr);

      // Default owns the chunk again; submitting default commits it.
      assert.equal((await r.runSd(["submit"])).status, 0);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\nB\n3\n4\n5\n");
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-extra / pure-deletion chunk", () => {
  it("assigns and submits a deletion-only chunk", async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\n2\n4\n5\n"); // deleted line 3
      const a = await r.newCl("cl-a");
      // The deletion sits at the line now holding "4" (worktree line 3).
      const assign = await r.runSd(["chunk", "-c", a, "f.txt:3-3"]);
      assert.equal(assign.status, 0, assign.stderr);

      assert.equal((await r.runSd(["submit", "-c", a])).status, 0);
      assert.equal(r.runGit(["show", "HEAD:f.txt"]).stdout, "1\n2\n4\n5\n");
    } finally {
      r.destroy();
    }
  });
});

describe("chunk-extra / ownership through an interior re-edit", () => {
  it("reports the original owner for a uniquely re-edited region", async () => {
    const r = new TestRepo({ seed: [["f.txt", "1\n2\n3\n4\n5\n", "init"]] });
    try {
      r.writeFile("f.txt", "1\nB\n3\n4\n5\n");
      const a = await r.newCl("cl-a");
      assert.equal((await r.runSd(["chunk", "-c", a, "f.txt:2-2"])).status, 0);
      r.writeFile("f.txt", "1\nC\n3\n4\n5\n");
      const before = r.readPending();
      const opened = await r.runSd(["opened", "-c", a]);
      assert.equal(opened.status, 0, opened.stdout || opened.stderr);
      const diff = await r.runSd(["diff", "-c", a]);
      assert.equal(diff.status, 0, diff.stdout || diff.stderr);
      assert.match(JSON.parse(diff.stdout).data.find((record: { path?: string }) => record.path === "f.txt")?.diff ?? "", /\+C/);
      assert.deepEqual(r.readPending(), before);
    } finally {
      r.destroy();
    }
  });
});
