// E2E scenarios for shelve / unshelve corner cases.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { TestRepo, distAvailable, canSymlink } from "../harness.js";

const skipAll = !distAvailable();

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string; hint?: string } {
  return JSON.parse(res.stdout);
}

function openedFiles(res: { stdout: string }): JsonRecord[] {
  const data = json(res).data as unknown as { changelists?: Array<{ cl: string; files?: JsonRecord[] }> };
  return (data.changelists ?? []).flatMap((c) => (c.files ?? []).map((f) => ({ ...f, cl: c.cl })));
}

describe("shelve / exec mode", () => {
  it("preserves the executable bit through shelve+unshelve", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["script.sh", "#!/bin/sh\necho hi\n", "first"]] });
    try {
      // Set exec mode via git's index (cross-platform safe).
      r.runGit(["update-index", "--chmod=+x", "script.sh"]);
      r.runGit(["commit", "-qm", "chmod +x"]);
      const src = await r.newCl("shelf-src");
      await r.open("edit", ["script.sh"], { cl: src, content: "#!/bin/sh\necho changed\n" });
      const sh = await r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Wipe local edit, then unshelve into a fresh CL.
      await r.runSd(["revert", "script.sh"]);
      r.runGit(["checkout", "--", "script.sh"]);
      const dst = await r.newCl("shelf-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      // Re-stage and inspect: index mode must remain 100755.
      r.runGit(["add", "script.sh"]);
      const mode = r.runGit(["ls-files", "-s", "script.sh"]).stdout.split(/\s+/)[0];
      assert.equal(mode, "100755",
        `exec bit lost across shelve: index mode is ${mode}, expected 100755`);
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / action round-trips", () => {
  it("shelve of an add recreates the file on unshelve", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("add-src");
      await r.open("add", ["new.txt"], { cl: src, content: "fresh\n" });
      const sh = await r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Remove from workspace and pending, then unshelve.
      await r.runSd(["revert", "new.txt"]);
      fs.rmSync(path.join(r.cwd, "new.txt"), { force: true });
      const dst = await r.newCl("add-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      assert.equal(r.readFile("new.txt"), "fresh\n");
      const files = openedFiles(await r.runSd(["opened", "-c", dst]));
      assert.ok(files.some((f) => f.path === "new.txt" && f.action === "add"));
    } finally {
      r.destroy();
    }
  });

  it("shelve of a delete unshelves as a re-delete entry", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("del-src");
      await r.open("delete", ["a.txt"], { cl: src });
      const sh = await r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Undo local delete-state and unshelve into fresh CL.
      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      const dst = await r.newCl("del-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      const files = openedFiles(await r.runSd(["opened", "-c", dst]));
      assert.ok(files.some((f) => f.path === "a.txt" && f.action === "delete"));
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / binary", () => {
  it("shelves and unshelves a binary file byte-exact", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["bin.dat", "init\n", "first"]] });
    try {
      const src = await r.newCl("bin-src");
      const payload = Buffer.from([0x00, 0xff, 0x7f, 0x80, 0xfe, 0x01, 0x00, 0xc3, 0x28]);
      r.writeBytes("bin.dat", payload);
      await r.runSd(["reopen", "-c", src, "bin.dat"]);
      const sh = await r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Wipe local copy.
      await r.runSd(["revert", "bin.dat"]);
      r.runGit(["checkout", "--", "bin.dat"]);
      const dst = await r.newCl("bin-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      assert.deepEqual(r.readBytes("bin.dat"), payload, "binary content not byte-exact");
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / atomicity", () => {
  it("unshelve of a multi-file CL does not silently overwrite a dirty workspace file", { skip: skipAll }, async () => {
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
      const sh = await r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Revert + reset, then make b.txt dirty so unshelve guard fires.
      await r.runSd(["revert", "a.txt"]);
      await r.runSd(["revert", "b.txt"]);
      r.runGit(["checkout", "--", "a.txt", "b.txt"]);
      r.writeFile("b.txt", "concurrent local change\n");
      const dst = await r.newCl("multi-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      // SD unshelve is non-atomic. We pin the safer behavior:
      // if b.txt collided, it must NOT have been silently overwritten and
      // must NOT appear in opened of dst.
      const files = openedFiles(await r.runSd(["opened", "-c", dst]));
      assert.equal(files.some((f) => f.path === "b.txt"), false,
        `unshelve recorded b.txt despite dirty conflict. status=${u.status} files=${JSON.stringify(files)}`);
      assert.equal(r.readFile("b.txt"), "concurrent local change\n",
        "user's local b.txt was silently overwritten by unshelve");
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / empty CL", () => {
  it("rejects shelve of an empty CL with a specific error", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = await r.newCl("empty");
      const sh = await r.runSd(["shelve", "-c", cl]);
      assert.notEqual(sh.status, 0);
      assert.match(json(sh).error ?? "", /no opened files|empty|nothing to/i);
    } finally {
      r.destroy();
    }
  });
});

describe("unshelve / overwrite refusal", () => {
  it("refuses to unshelve when the workspace file has real WIP", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("wip-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "from-shelf\n" });
      await r.runSd(["shelve", "-c", src]);
      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Now make a fresh edit (real WIP) in a separate CL and try to unshelve.
      const dst = await r.newCl("wip-dst");
      await r.open("edit", ["a.txt"], { cl: dst, content: "real-local-wip\n" });
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.notEqual(u.status, 0, "unshelve overwrote real WIP");
      assert.equal(r.readFile("a.txt"), "real-local-wip\n", "WIP file was modified");
    } finally {
      r.destroy();
    }
  });
});

describe("unshelve / three-way guard", () => {
  it("allows unshelve when workspace is pristine at have-rev even if shelf differs", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("pristine-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelf-content\n" });
      await r.runSd(["shelve", "-c", src]);
      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Workspace is pristine at have-rev ("a\n"); shelf has "shelf-content".
      const dst = await r.newCl("pristine-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, `pristine unshelve refused: ${u.stderr}`);
      assert.equal(r.readFile("a.txt"), "shelf-content\n");
    } finally {
      r.destroy();
    }
  });

  it("is a no-op when workspace already matches the shelf content", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("match-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "twin\n" });
      await r.runSd(["shelve", "-c", src]);
      // Don't revert — leave workspace == shelf.
      const dst = await r.newCl("match-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, `matching-shelf unshelve refused: ${u.stderr}`);
      assert.equal(r.readFile("a.txt"), "twin\n");
    } finally {
      r.destroy();
    }
  });

  it("refuses dirty workspace whose content differs from both shelf and have", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("dirty-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "from-shelf\n" });
      await r.runSd(["shelve", "-c", src]);
      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Dirty workspace that doesn't match shelf and doesn't match have.
      r.writeFile("a.txt", "diverged-third-thing\n");
      const dst = await r.newCl("dirty-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.notEqual(u.status, 0, "dirty unshelve should refuse");
      assert.equal(r.readFile("a.txt"), "diverged-third-thing\n");
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / HEAD advanced past basis", () => {
  it("handles unshelve when HEAD advanced past the shelf basis", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = await r.newCl("head-src");
      await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      await r.runSd(["shelve", "-c", src]);
      await r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Advance HEAD externally.
      r.writeFile("a.txt", "head-advanced\n");
      r.runGit(["add", "a.txt"]);
      r.runGit(["commit", "-qm", "advance head"]);
      // Workspace pristine at NEW have. Pristine-guard should allow.
      const dst = await r.newCl("head-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, `unshelve after HEAD-advance refused: ${u.stderr}`);
      assert.equal(r.readFile("a.txt"), "shelved\n");
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / file added since shelf", () => {
  it("unshelve restores a shelved-add even when have-rev doesn't contain the path", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["seed.txt", "seed\n", "first"]] });
    try {
      const src = await r.newCl("addshelf-src");
      await r.open("add", ["newshelf.txt"], { cl: src, content: "fresh-add\n" });
      await r.runSd(["shelve", "-c", src]);
      await r.runSd(["revert", "newshelf.txt"]);
      fs.rmSync(path.join(r.cwd, "newshelf.txt"), { force: true });
      const dst = await r.newCl("addshelf-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      assert.equal(r.readFile("newshelf.txt"), "fresh-add\n");
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / symlink", () => {
  it("either round-trips a symlink intentionally or refuses with a clear message", { skip: skipAll }, async () => {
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
      const ed = await r.runSd(["reopen", "-c", src, "link"]);
      if (ed.status !== 0) {
        // Decision: refuse symlinks entirely. That's acceptable.
        assert.match(json(ed).error ?? "", /symlink|not a regular file|not supported/i);
        return;
      }
      const sh = await r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      await r.runSd(["revert", "link"]);
      r.runGit(["checkout", "--", "link"]);
      const dst = await r.newCl("sym-dst");
      const u = await r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      const lst = fs.lstatSync(path.join(r.cwd, "link"));
      assert.ok(lst.isSymbolicLink(), "symlink-ness lost across shelve/unshelve");
    } finally {
      r.destroy();
    }
  });
});
