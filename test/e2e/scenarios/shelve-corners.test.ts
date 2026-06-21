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
  return json(res).data.filter((r) => r.kind === "file");
}

describe("shelve / exec mode", () => {
  it("preserves the executable bit through shelve+unshelve", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["script.sh", "#!/bin/sh\necho hi\n", "first"]] });
    try {
      // Set exec mode via git's index (cross-platform safe).
      r.runGit(["update-index", "--chmod=+x", "script.sh"]);
      r.runGit(["commit", "-qm", "chmod +x"]);
      const src = r.newCl("shelf-src");
      r.open("edit", ["script.sh"], { cl: src, content: "#!/bin/sh\necho changed\n" });
      const sh = r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Wipe local edit, then unshelve into a fresh CL.
      r.runSd(["revert", "script.sh"]);
      r.runGit(["checkout", "--", "script.sh"]);
      const dst = r.newCl("shelf-dst");
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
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
  it("shelve of an add recreates the file on unshelve", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = r.newCl("add-src");
      r.open("add", ["new.txt"], { cl: src, content: "fresh\n" });
      const sh = r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Remove from workspace and pending, then unshelve.
      r.runSd(["revert", "new.txt"]);
      fs.rmSync(path.join(r.cwd, "new.txt"), { force: true });
      const dst = r.newCl("add-dst");
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      assert.equal(r.readFile("new.txt"), "fresh\n");
      const files = openedFiles(r.runSd(["opened", "-c", dst]));
      assert.ok(files.some((f) => f.path === "new.txt" && f.action === "add"));
    } finally {
      r.destroy();
    }
  });

  it("shelve of a delete unshelves as a re-delete entry", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = r.newCl("del-src");
      r.open("delete", ["a.txt"], { cl: src });
      const sh = r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Undo local delete-state and unshelve into fresh CL.
      r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      const dst = r.newCl("del-dst");
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      const files = openedFiles(r.runSd(["opened", "-c", dst]));
      assert.ok(files.some((f) => f.path === "a.txt" && f.action === "delete"));
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / binary", () => {
  it("shelves and unshelves a binary file byte-exact", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["bin.dat", "init\n", "first"]] });
    try {
      const src = r.newCl("bin-src");
      const payload = Buffer.from([0x00, 0xff, 0x7f, 0x80, 0xfe, 0x01, 0x00, 0xc3, 0x28]);
      r.writeBytes("bin.dat", payload);
      r.runSd(["reopen", "-c", src, "bin.dat"]);
      const sh = r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Wipe local copy.
      r.runSd(["revert", "bin.dat"]);
      r.runGit(["checkout", "--", "bin.dat"]);
      const dst = r.newCl("bin-dst");
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      assert.deepEqual(r.readBytes("bin.dat"), payload, "binary content not byte-exact");
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / atomicity", () => {
  it("unshelve of a multi-file CL does not silently overwrite a dirty workspace file", { skip: skipAll }, () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      const src = r.newCl("multi-src");
      r.open("edit", ["a.txt"], { cl: src, content: "edited-a\n" });
      r.open("edit", ["b.txt"], { cl: src, content: "edited-b\n" });
      const sh = r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      // Revert + reset, then make b.txt dirty so unshelve guard fires.
      r.runSd(["revert", "a.txt"]);
      r.runSd(["revert", "b.txt"]);
      r.runGit(["checkout", "--", "a.txt", "b.txt"]);
      r.writeFile("b.txt", "concurrent local change\n");
      const dst = r.newCl("multi-dst");
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
      // SD unshelve is non-atomic. We pin the safer behavior:
      // if b.txt collided, it must NOT have been silently overwritten and
      // must NOT appear in opened of dst.
      const files = openedFiles(r.runSd(["opened", "-c", dst]));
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
  it("rejects shelve of an empty CL with a specific error", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const cl = r.newCl("empty");
      const sh = r.runSd(["shelve", "-c", cl]);
      assert.notEqual(sh.status, 0);
      assert.match(json(sh).error ?? "", /no opened files|empty|nothing to/i);
    } finally {
      r.destroy();
    }
  });
});

describe("unshelve / overwrite refusal", () => {
  it("refuses to unshelve when the workspace file has real WIP", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = r.newCl("wip-src");
      r.open("edit", ["a.txt"], { cl: src, content: "from-shelf\n" });
      r.runSd(["shelve", "-c", src]);
      r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Now make a fresh edit (real WIP) in a separate CL and try to unshelve.
      const dst = r.newCl("wip-dst");
      r.open("edit", ["a.txt"], { cl: dst, content: "real-local-wip\n" });
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.notEqual(u.status, 0, "unshelve overwrote real WIP");
      assert.equal(r.readFile("a.txt"), "real-local-wip\n", "WIP file was modified");
    } finally {
      r.destroy();
    }
  });
});

describe("unshelve / three-way guard", () => {
  it("allows unshelve when workspace is pristine at have-rev even if shelf differs", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = r.newCl("pristine-src");
      r.open("edit", ["a.txt"], { cl: src, content: "shelf-content\n" });
      r.runSd(["shelve", "-c", src]);
      r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Workspace is pristine at have-rev ("a\n"); shelf has "shelf-content".
      const dst = r.newCl("pristine-dst");
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, `pristine unshelve refused: ${u.stderr}`);
      assert.equal(r.readFile("a.txt"), "shelf-content\n");
    } finally {
      r.destroy();
    }
  });

  it("is a no-op when workspace already matches the shelf content", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = r.newCl("match-src");
      r.open("edit", ["a.txt"], { cl: src, content: "twin\n" });
      r.runSd(["shelve", "-c", src]);
      // Don't revert — leave workspace == shelf.
      const dst = r.newCl("match-dst");
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, `matching-shelf unshelve refused: ${u.stderr}`);
      assert.equal(r.readFile("a.txt"), "twin\n");
    } finally {
      r.destroy();
    }
  });

  it("refuses dirty workspace whose content differs from both shelf and have", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = r.newCl("dirty-src");
      r.open("edit", ["a.txt"], { cl: src, content: "from-shelf\n" });
      r.runSd(["shelve", "-c", src]);
      r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Dirty workspace that doesn't match shelf and doesn't match have.
      r.writeFile("a.txt", "diverged-third-thing\n");
      const dst = r.newCl("dirty-dst");
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.notEqual(u.status, 0, "dirty unshelve should refuse");
      assert.equal(r.readFile("a.txt"), "diverged-third-thing\n");
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / HEAD advanced past basis", () => {
  it("handles unshelve when HEAD advanced past the shelf basis", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const src = r.newCl("head-src");
      r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      r.runSd(["shelve", "-c", src]);
      r.runSd(["revert", "a.txt"]);
      r.runGit(["checkout", "--", "a.txt"]);
      // Advance HEAD externally.
      r.writeFile("a.txt", "head-advanced\n");
      r.runGit(["add", "a.txt"]);
      r.runGit(["commit", "-qm", "advance head"]);
      // Workspace pristine at NEW have. Pristine-guard should allow.
      const dst = r.newCl("head-dst");
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, `unshelve after HEAD-advance refused: ${u.stderr}`);
      assert.equal(r.readFile("a.txt"), "shelved\n");
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / file added since shelf", () => {
  it("unshelve restores a shelved-add even when have-rev doesn't contain the path", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["seed.txt", "seed\n", "first"]] });
    try {
      const src = r.newCl("addshelf-src");
      r.open("add", ["newshelf.txt"], { cl: src, content: "fresh-add\n" });
      r.runSd(["shelve", "-c", src]);
      r.runSd(["revert", "newshelf.txt"]);
      fs.rmSync(path.join(r.cwd, "newshelf.txt"), { force: true });
      const dst = r.newCl("addshelf-dst");
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      assert.equal(r.readFile("newshelf.txt"), "fresh-add\n");
    } finally {
      r.destroy();
    }
  });
});

describe("shelve / symlink", () => {
  it("either round-trips a symlink intentionally or refuses with a clear message", { skip: skipAll }, () => {
    const r = new TestRepo({ seed: [["target.txt", "target\n", "first"]] });
    if (!canSymlink(r)) {
      r.destroy();
      return; // platform doesn't allow non-admin symlinks
    }
    try {
      r.mkSymlink("link", "target.txt");
      r.runGit(["add", "link"]);
      r.runGit(["commit", "-qm", "add symlink"]);
      const src = r.newCl("sym-src");
      // Re-point the symlink so its blob differs from HEAD; auto-discovery opens it.
      fs.rmSync(path.join(r.cwd, "link"));
      r.mkSymlink("link", "./target.txt");
      const ed = r.runSd(["reopen", "-c", src, "link"]);
      if (ed.status !== 0) {
        // Decision: refuse symlinks entirely. That's acceptable.
        assert.match(json(ed).error ?? "", /symlink|not a regular file|not supported/i);
        return;
      }
      const sh = r.runSd(["shelve", "-c", src]);
      assert.equal(sh.status, 0, sh.stderr);
      r.runSd(["revert", "link"]);
      r.runGit(["checkout", "--", "link"]);
      const dst = r.newCl("sym-dst");
      const u = r.runSd(["unshelve", "-s", src, "-c", dst]);
      assert.equal(u.status, 0, u.stderr);
      const lst = fs.lstatSync(path.join(r.cwd, "link"));
      assert.ok(lst.isSymbolicLink(), "symlink-ness lost across shelve/unshelve");
    } finally {
      r.destroy();
    }
  });
});
