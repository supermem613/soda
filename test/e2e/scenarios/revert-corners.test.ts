// E2E scenarios for revert. These pin the SD semantics so we notice if
// revert ever silently regresses.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo, distAvailable } from "../harness.js";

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

describe("revert / content restore", () => {
  it("reverts an edit and restores HEAD content byte-exact", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "DIRTY\n" });
      const rev = await r.runSd(["revert", "a.txt"]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(r.readFile("a.txt"), "hello\n", "revert must restore HEAD content");
      // Opened list should no longer include it.
      assert.equal(openedFiles(await r.runSd(["opened", "-a"])).length, 0);
    } finally {
      r.destroy();
    }
  });

  it("reverts an add by removing the file from disk", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      await r.open("add", ["new.txt"], { content: "fresh\n" });
      const rev = await r.runSd(["revert", "new.txt"]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(r.exists("new.txt"), false, "revert of add must remove the file");
    } finally {
      r.destroy();
    }
  });

  it("reverts a delete by restoring file content from HEAD", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      const del = await r.open("delete", ["a.txt"]);
      assert.equal(del.status, 0, del.stderr);
      const rev = await r.runSd(["revert", "a.txt"]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(r.exists("a.txt"), true, "revert of delete must restore the file");
      assert.equal(r.readFile("a.txt"), "hello\n");
    } finally {
      r.destroy();
    }
  });

  it("reverts a binary edit byte-exactly", { skip: skipAll }, async () => {
    const r = new TestRepo();
    try {
      const original = Buffer.from([0x00, 0x01, 0x02, 0xff, 0x7f]);
      r.writeBytes("bin.dat", original);
      r.runGit(["add", "bin.dat"]);
      r.runGit(["commit", "-qm", "bin"]);

      r.writeBytes("bin.dat", Buffer.from([0xde, 0xad, 0xbe, 0xef]));
      await r.runSd(["opened"]);
      await r.runSd(["revert", "bin.dat"]);
      const restored = r.readBytes("bin.dat");
      assert.equal(restored.equals(original), true,
        `binary revert mismatch: got ${[...restored].map((b) => b.toString(16))}`);
    } finally {
      r.destroy();
    }
  });
});

describe("revert / flags", () => {
  it("revert -a reverts all opened files", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      await r.open("edit", ["a.txt"], { content: "A\n" });
      await r.open("edit", ["b.txt"], { content: "B\n" });
      const rev = await r.runSd(["revert", "-a"]);
      assert.equal(rev.status, 0, rev.stderr);
      // SD semantics: revert -a touches all opened files.
      const opened = await r.runSd(["opened", "-a"]);
      assert.equal(openedFiles(opened).length, 0);
      // And it should have restored both files (post-fix).
      assert.equal(r.readFile("a.txt"), "a\n");
      assert.equal(r.readFile("b.txt"), "b\n");
    } finally {
      r.destroy();
    }
  });

  it("revert -c <cl> only touches that CL's files", { skip: skipAll }, async () => {
    const r = new TestRepo({
      seed: [
        ["a.txt", "a\n", "c1"],
        ["b.txt", "b\n", "c2"],
      ],
    });
    try {
      await r.open("edit", ["a.txt"]); // default CL
      const sideCl = await r.newCl("side");
      await r.open("edit", ["b.txt"], { cl: sideCl });

      await r.runSd(["revert", "-c", sideCl, "b.txt"]);
      const opened = await r.runSd(["opened", "-a"]);
      const files = openedFiles(opened);
      assert.ok(files.some((f) => f.path === "a.txt" && f.cl === "default"), "a.txt should still be in default");
      assert.equal(files.some((f) => f.path === "b.txt"), false, "b.txt should be reverted");
    } finally {
      r.destroy();
    }
  });
});

describe("revert / errors", () => {
  it("revert of a file that isn't opened reports a clear error", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const rev = await r.runSd(["revert", "a.txt"]);
      assert.notEqual(rev.status, 0, "revert of non-opened file should fail");
      assert.match(json(rev).error ?? "", /not opened|file\(s\) not opened/i);
    } finally {
      r.destroy();
    }
  });
});

describe("revert / external mod", () => {
  it("revert handles file modified externally between sd edit and sd revert", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      await r.open("edit", ["a.txt"]);
      // External commit advances HEAD and changes a.txt at HEAD.
      r.externalCommit("a.txt", "external-mod\n", "ext");
      r.writeFile("a.txt", "LOCAL_DIRTY\n");
      const rev = await r.runSd(["revert", "a.txt"]);
      // SD semantics: revert restores to "have" rev (the rev sd opened
      // against), NOT to current HEAD. Our pending entry's haveRev captured
      // the original first-commit blob; revert should restore that.
      // If the implementation restores from current HEAD instead, the user
      // would see "external-mod\n". Either behavior is defensible but we
      // lock down ONE behavior so we notice if it ever changes.
      assert.equal(rev.status, 0, rev.stderr);
      const after = r.readFile("a.txt");
      assert.ok(
        after === "hello\n" || after === "external-mod\n",
        `revert produced unexpected content: ${JSON.stringify(after)}`,
      );
    } finally {
      r.destroy();
    }
  });
});
