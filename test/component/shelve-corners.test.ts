// Component scenarios for shelf save / restore corner cases.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { TestRepo, canSymlink } from "./harness.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string; hint?: string } {
  return JSON.parse(res.stdout);
}

function openedFiles(res: { stdout: string }): JsonRecord[] {
  const data = /* SAFETY: asserted as { changelists?: Array<{ cl: string; files?: JsonRecord[] }> }. */ json(res).data as { changelists?: Array<{ cl: string; files?: JsonRecord[] }> };
  return (data.changelists ?? []).flatMap((c) => (c.files ?? []).map((f) => ({ ...f, cl: c.cl })));
}

async function idForSource(r: TestRepo, sourceCl: string): Promise<string> {
  const listed = json(await r.runSd(["shelf", "list"]));
  const row = listed.data.find((e) => e.sourceCl === sourceCl);
  assert.ok(row, `no shelf for source ${sourceCl}: ${JSON.stringify(listed.data)}`);
  return /* SAFETY: asserted as string. */ row.id as string;
}

describe("shelf / action round-trips", () => {
  it("shelf save of an add restores the file", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("add-src");
      await r.open("add", ["new.txt"], { cl: src, content: "fresh\n" });
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Remove from workspace and pending, then restore the shelf.
      await r.runSd(["revert", "new.txt"]);
      fs.rmSync(path.join(r.cwd, "new.txt"), { force: true });
      const dst = await r.newCl("add-dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      assert.equal(r.readFile("new.txt"), "fresh\n");
      const files = openedFiles(await r.runSd(["opened", "-c", dst]));
      assert.ok(files.some((f) => f.path === "new.txt" && f.action === "add"));
    } finally {
      r.destroy();
    }
  });

  it("shelf save of a delete restores as a re-delete entry", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("del-src");
      await r.open("delete", ["a.txt"], { cl: src });
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Undo local delete-state and restore into a fresh CL.
      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      const dst = await r.newCl("del-dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      const files = openedFiles(await r.runSd(["opened", "-c", dst]));
      assert.ok(files.some((f) => f.path === "a.txt" && f.action === "delete"));
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / binary", () => {
  it("shelf saves and restores a binary file byte-exact", async () => {
    const r = new TestRepo({ seed: [["bin.dat", "init\n", "first"]] });
    try {
      const src = await r.newCl("bin-src");
      const payload = Buffer.from([0x00, 0xff, 0x7f, 0x80, 0xfe, 0x01, 0x00, 0xc3, 0x28]);
      r.writeBytes("bin.dat", payload);
      await r.runSd(["assign", "-c", src, "bin.dat"]);
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Wipe local copy.
      await r.runSd(["revert", "bin.dat"]);
      r.runGit(["checkout", "--", "bin.dat"]);
      const dst = await r.newCl("bin-dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      assert.deepEqual(r.readBytes("bin.dat"), payload, "binary content not byte-exact");
    } finally {
      r.destroy();
    }
  });
});

describe("shelf restore / atomicity", () => {
  it("shelf restore of a multi-file CL does not silently overwrite a dirty workspace file", async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      const src = await r.newCl("multi-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "edited-a\n" });
      await r.open("edit", ["b.txt"], { cl: src, content: "edited-b\n" });
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Revert + reset, then make b.txt dirty so shelf restore guard fires.
      await r.runSd(["revert", "a.txt"]);
      await r.runSd(["revert", "b.txt"]);
      r.runGit(["checkout", "--", "a.txt", "b.txt"]);
      r.writeFile("b.txt", "concurrent local change\n");
      const dst = await r.newCl("multi-dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      // SD shelf restore is non-atomic. We pin the safer behavior:
      // if b.txt collided, it must NOT have been silently overwritten and
      // must NOT appear in opened of dst.
      const files = openedFiles(await r.runSd(["opened", "-c", dst]));
      assert.equal(files.some((f) => f.path === "b.txt"), false,
        `shelf restore recorded b.txt despite dirty conflict. status=${u.status} files=${JSON.stringify(files)}`);
      assert.equal(r.readFile("b.txt"), "concurrent local change\n",
        "user's local b.txt was silently overwritten by shelf restore");
    } finally {
      r.destroy();
    }
  });
});

describe("shelf / empty CL", () => {
  it("rejects shelf save of an empty CL with a specific error", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("empty");
      const sh = await r.runSd(["shelf", "save", cl]);
      assert.notEqual(sh.status, 0);
      assert.match(json(sh).error ?? "", /no opened files|empty|nothing to/i);
    } finally {
      r.destroy();
    }
  });
});

describe("shelf restore / overwrite refusal", () => {
  it("refuses to restore a shelf when the workspace file has real WIP", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("wip-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "from-shelf\n" });
      await r.runSd(["shelf", "save", src]);
      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Now make a fresh edit (real WIP) in a separate CL and try to restore the shelf.
      const dst = await r.newCl("wip-dst");
      await r.open("edit", ["a.txt"], { cl: dst, content: "real-local-wip\n" });
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.notEqual(u.status, 0, "shelf restore overwrote real WIP");
      assert.equal(r.readFile("a.txt"), "real-local-wip\n", "WIP file was modified");
    } finally {
      r.destroy();
    }
  });
});

describe("shelf restore / three-way guard", () => {
  it("allows shelf restore when workspace is pristine at have-rev even if shelf differs", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("pristine-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelf-content\n" });
      await r.runSd(["shelf", "save", src]);
      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Workspace is pristine at have-rev ("a\n"); shelf has "shelf-content".
      const dst = await r.newCl("pristine-dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(u.status, 0, `pristine shelf restore refused: ${u.stderr}`);
      assert.equal(r.readFile("a.txt"), "shelf-content\n");
    } finally {
      r.destroy();
    }
  });

  it("is a no-op when workspace already matches the shelf content", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("match-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "twin\n" });
      await r.runSd(["shelf", "save", src]);
      // Don't revert — leave workspace == shelf.
      const dst = await r.newCl("match-dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(u.status, 0, `matching-shelf restore refused: ${u.stderr}`);
      assert.equal(r.readFile("a.txt"), "twin\n");
    } finally {
      r.destroy();
    }
  });

  it("refuses dirty workspace whose content differs from both shelf and have", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("dirty-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "from-shelf\n" });
      await r.runSd(["shelf", "save", src]);
      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Dirty workspace that doesn't match shelf and doesn't match have.
      r.writeFile("a.txt", "diverged-third-thing\n");
      const dst = await r.newCl("dirty-dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.notEqual(u.status, 0, "dirty shelf restore should refuse");
      assert.equal(r.readFile("a.txt"), "diverged-third-thing\n");
    } finally {
      r.destroy();
    }
  });
});

describe("shelf restore / HEAD advanced past basis", () => {
  it("records an edit/edit conflict when HEAD and the shelf both changed the same lines", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("head-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      await r.runSd(["shelf", "save", src]);
      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Advance HEAD externally with an overlapping edit.
      r.writeFile("a.txt", "head-advanced\n");
      r.runGit(["add", "a.txt"]);
      r.runGit(["commit", "-qm", "advance head"]);
      // Workspace pristine at NEW have. Pristine-guard should allow; merge must
      // not silently overwrite HEAD with the shelved whole file.
      const dst = await r.newCl("head-dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(u.status, 0, `shelf restore after HEAD-advance refused: ${u.stderr}`);
      const body = r.readFile("a.txt");
      assert.match(
        body,
        /^(<<<<<<<|=======|>>>>>>>)/m,
        `overlapping HEAD advance must leave conflict markers, got: ${JSON.stringify(body)}`,
      );
      assert.match(body, /shelved/);
      assert.match(body, /head-advanced/);
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / file added since shelf", () => {
  it("shelf restore restores a saved add even when have-rev doesn't contain the path", async () => {
    const r = new TestRepo({ seed: [["seed.txt", "seed\n", "first"]] });
    try {
      const src = await r.newCl("addshelf-src");
      await r.open("add", ["newshelf.txt"], { cl: src, content: "fresh-add\n" });
      await r.runSd(["shelf", "save", src]);
      await r.runSd(["revert", "newshelf.txt"]);
      fs.rmSync(path.join(r.cwd, "newshelf.txt"), { force: true });
      const dst = await r.newCl("addshelf-dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      assert.equal(r.readFile("newshelf.txt"), "fresh-add\n");
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / symlink", () => {
  it("either round-trips a symlink intentionally or refuses with a clear message", async () => {
    const r = new TestRepo({ seed: [["target.txt", "target\n", "first"]] });
    if (!canSymlink(r)) {
      r.destroy();
      return; // platform doesn't allow non-admin symlinks
    }
    try {
      r.mkSymlink("link", "target.txt");
      r.runGit(["add", "link"]);
      r.runGit(["commit", "-qm", "add symlink"]);
      const src = await r.newCl("sym-src");
      // Re-point the symlink so its blob differs from HEAD; auto-discovery opens it.
      fs.rmSync(path.join(r.cwd, "link"));
      r.mkSymlink("link", "./target.txt");
      const ed = await r.runSd(["assign", "-c", src, "link"]);
      if (ed.status !== 0) {
        // Decision: refuse symlinks entirely. That's acceptable.
        assert.match(json(ed).error ?? "", /symlink|not a regular file|not supported/i);
        return;
      }
      const sh = await r.runSd(["shelf", "save", src]);
      assert.equal(sh.status, 0, sh.stderr);
      await r.runSd(["revert", "link"]);
      r.runGit(["checkout", "--", "link"]);
      const dst = await r.newCl("sym-dst");
      const u = await r.runSd(["shelf", "restore", await idForSource(r, src), "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      const lst = fs.lstatSync(path.join(r.cwd, "link"));
      assert.ok(lst.isSymbolicLink(), "symlink-ness lost across shelf save/restore");
    } finally {
      r.destroy();
    }
  });
});
