// Component scenarios for revert. These pin the SD semantics so we notice if
// revert ever silently regresses.

import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import { testGitBackend } from "../support/testBackend.js";

type JsonScalar = string | number | boolean;
type JsonRecord = Record<string, JsonScalar | JsonScalar[]>;

function json(res: { stdout: string }): { ok: boolean; command: string; data: JsonRecord[]; error?: string; hint?: string } {
  return JSON.parse(res.stdout);
}

function openedFiles(res: { stdout: string }): JsonRecord[] {
  const data = /* SAFETY: asserted as { changelists?: Array<{ cl: string; files?: JsonRecord[] }> }. */ json(res).data as { changelists?: Array<{ cl: string; files?: JsonRecord[] }> };
  return (data.changelists ?? []).flatMap((c) => (c.files ?? []).map((f) => ({ ...f, cl: c.cl })));
}

function values(v: JsonScalar | JsonScalar[] | undefined): string[] {
  if (Array.isArray(v)) {
    return v.map(String);
  }
  return v === undefined ? [] : [String(v)];
}

async function seedAndSubmit(r: TestRepo, edits: Array<{ rel: string; content: string | null }>, desc: string): Promise<string> {
  for (const e of edits) {
    if (e.content === null) {
      const del = await r.open("delete", [e.rel]);
      assert.equal(del.status, 0, del.stderr);
    } else if (r.exists(e.rel)) {
      const edit = await r.open("edit", [e.rel], { content: e.content });
      assert.equal(edit.status, 0, edit.stderr);
    } else {
      const add = await r.open("add", [e.rel], { content: e.content });
      assert.equal(add.status, 0, add.stderr);
    }
  }
  const sub = await r.runSd(["submit", "-d", desc]);
  assert.equal(sub.status, 0, sub.stderr);
  return String(json(sub).data[0].submittedChange);
}

describe("revert / content restore", () => {
  it("reverts an edit and restores HEAD content byte-exact", async () => {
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

  it("reverts an add by removing the file from disk", async () => {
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

  it("revert . at repo root targets opened files under cwd", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"], ["sub/b.txt", "world\n", "second"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "A\n" });
      await r.open("edit", ["sub/b.txt"], { content: "B\n" });
      const rev = await r.runSd(["revert", "."]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(r.readFile("a.txt"), "hello\n", "repo-root dot revert should restore root file");
      assert.equal(r.readFile("sub/b.txt"), "world\n", "repo-root dot revert should restore nested file");
      const opened = openedFiles(await r.runSd(["opened", "-a"]));
      assert.equal(opened.length, 0, `expected no opened files after repo-root dot revert, got ${JSON.stringify(opened)}`);
    } finally {
      r.destroy();
    }
  });

  it("revert . from a subdirectory only targets opened files under that cwd", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"], ["sub/b.txt", "world\n", "second"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "A\n" });
      await r.open("edit", ["sub/b.txt"], { content: "B\n" });
      const rev = await r.runSdIn(path.join(r.cwd, "sub"), ["revert", "."]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(r.readFile("a.txt"), "A\n", "root file should stay dirty when subdir dot revert is used");
      assert.equal(r.readFile("sub/b.txt"), "world\n", "subdir dot revert should restore subdir file");
      const opened = openedFiles(await r.runSd(["opened", "-a"]));
      assert.ok(opened.some((f) => f.path === "a.txt"), "root file should still be opened");
      assert.equal(opened.some((f) => f.path === "sub/b.txt"), false, "subdir file should no longer be opened");
    } finally {
      r.destroy();
    }
  });

  it("explicit revert un-opens a stale opened edit with an empty have-revision when the worktree already matches HEAD", async () => {
    const r = new TestRepo({ seed: [["a.txt", "hello\n", "first"]] });
    try {
      r.writeFile("a.txt", "hello\n");
      await r.runSd(["opened"]);
      const now = new Date().toISOString();
      const initWorkspace = await r.runSd(["change", "stale-holder"]);
      assert.equal(initWorkspace.status, 0, initWorkspace.stderr);
      const pending = {
        version: 3,
        changelists: {
          default: {
            description: "",
            files: [
              {
                workspacePath: r.abs("a.txt"),
                depotPath: "//depot/a.txt",
                action: "edit",
                type: "text",
                haveRev: "",
                openedAt: now,
              },
            ],
            createdAt: now,
            updatedAt: now,
          },
        },
      };
      r.writePendingRaw(`${JSON.stringify(pending, null, 2)}\n`);

      const rev = await r.runSd(["revert", "a.txt"]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(r.readFile("a.txt"), "hello\n", "revert should leave the file bytes unchanged");
      assert.equal(openedFiles(await r.runSd(["opened", "-a"])).length, 0);
    } finally {
      r.destroy();
    }
  });

  it("reverts a delete by restoring file content from HEAD", async () => {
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

  it("reverts a binary edit byte-exactly", async () => {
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

describe("revert / submitted changes", () => {
  it("refuses submitted-change revert when same-path content is staged in the git index", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const change = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      assert.equal(r.readFile("a.txt"), "v2\n", "precondition: worktree should reflect submitted content");

      r.writeFile("a.txt", "staged\n");
      assert.equal(r.runGit(["add", "a.txt"]).status, 0, "failed to stage conflicting content");
      r.writeFile("a.txt", "v2\n");
      assert.equal(r.readFile("a.txt"), "v2\n");

      const rev = await r.runSd(["revert", change]);
      assert.notEqual(rev.status, 0, rev.stderr);
      assert.match(json(rev).error ?? "", /has staged changes in the git index|already opened/i);
      assert.equal(r.readFile("a.txt"), "v2\n", "worktree should remain at submitted HEAD content");
      const stagedStillPresent = r.runGit(["diff", "--cached", "--quiet", "--", "a.txt"]);
      assert.notEqual(stagedStillPresent.status, 0, "staged content should remain in the index after refusal");
    } finally {
      r.destroy();
    }
  });

  it("reverting an edit restores parent content and opens for edit in a new CL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      const change = await seedAndSubmit(r, [{ rel: "a.txt", content: "v2\n" }], "edit a");
      const rev = await r.runSd(["revert", change]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(values(json(rev).data[0].paths).length, 1);
      assert.deepEqual(values(json(rev).data[0].paths), ["a.txt"]);
      assert.equal(r.readFile("a.txt"), "v1\n", "working tree must hold parent content");
      const opened = await r.runSd(["opened", "-a"]);
      assert.equal(openedFiles(opened).find((f) => f.path === "a.txt")?.action, "edit");
    } finally {
      r.destroy();
    }
  });

  it("reverting an add removes the file and opens it for delete in a new CL", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "init"]] });
    try {
      const change = await seedAndSubmit(r, [{ rel: "new.txt", content: "hello\n" }], "add new");
      assert.ok(r.exists("new.txt"), "precondition: file present after add submit");
      const rev = await r.runSd(["revert", change]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.deepEqual(values(json(rev).data[0].paths), ["new.txt"]);
      assert.ok(!r.exists("new.txt"), "file must be removed from working tree");
      const opened = await r.runSd(["opened", "-a"]);
      assert.equal(openedFiles(opened).find((f) => f.path === "new.txt")?.action, "delete");
    } finally {
      r.destroy();
    }
  });

  it("reverting a delete restores the file from parent and opens for add", async () => {
    const r = new TestRepo({ seed: [["a.txt", "orig\n", "init"]] });
    try {
      const change = await seedAndSubmit(r, [{ rel: "a.txt", content: null }], "rm a");
      assert.ok(!r.exists("a.txt"), "precondition: deleted after submit");
      const rev = await r.runSd(["revert", change]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.deepEqual(values(json(rev).data[0].paths), ["a.txt"]);
      assert.ok(r.exists("a.txt"));
      assert.equal(r.readFile("a.txt"), "orig\n");
      const opened = await r.runSd(["opened", "-a"]);
      assert.equal(openedFiles(opened).find((f) => f.path === "a.txt")?.action, "add");
    } finally {
      r.destroy();
    }
  });

  it("reverting mixed submitted changes opens the inverse action for each path", async () => {
    const r = new TestRepo({
      seed: [
        ["keep.txt", "k\n", "c1"],
        ["modme.txt", "m1\n", "c2"],
        ["killme.txt", "to-die\n", "c3"],
      ],
    });
    try {
      const change = await seedAndSubmit(
        r,
        [
          { rel: "modme.txt", content: "m2\n" },
          { rel: "killme.txt", content: null },
          { rel: "newfile.txt", content: "fresh\n" },
        ],
        "mixed",
      );
      const rev = await r.runSd(["revert", change]);
      assert.equal(rev.status, 0, rev.stderr);
      const paths = values(json(rev).data[0].paths);
      assert.ok(paths.includes("modme.txt"));
      assert.ok(paths.includes("killme.txt"));
      assert.ok(paths.includes("newfile.txt"));
      const files = openedFiles(await r.runSd(["opened", "-a"]));
      assert.equal(files.find((f) => f.path === "modme.txt")?.action, "edit");
      assert.equal(files.find((f) => f.path === "killme.txt")?.action, "add");
      assert.equal(files.find((f) => f.path === "newfile.txt")?.action, "delete");
      assert.equal(r.readFile("modme.txt"), "m1\n");
      assert.equal(r.readFile("killme.txt"), "to-die\n");
      assert.ok(!r.exists("newfile.txt"));
    } finally {
      r.destroy();
    }
  });
});

describe("revert / flags", () => {
  it("reports captured restore progress without changing the JSON success envelope", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "c1"], ["b.txt", "b\n", "c2"]] });
    try {
      await r.open("edit", ["a.txt"], { content: "A\n" });
      await r.open("edit", ["b.txt"], { content: "B\n" });

      const rev = await r.runSd(["revert", "-a"]);
      assert.equal(rev.status, 0, rev.stderr);
      assert.equal(json(rev).ok, true);
      assert.equal(json(rev).command, "revert");
      assert.match(rev.stderr, /sd revert restore.*0%.*0\/2/);
      assert.match(rev.stderr, /sd revert restore.*100%.*2\/2/);
      assert.equal(r.readFile("a.txt"), "a\n");
      assert.equal(r.readFile("b.txt"), "b\n");
    } finally {
      r.destroy();
    }
  });

  it("revert -a reverts all opened files", async () => {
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

  it("revert -a batch-validates restore blob types", async () => {
    const r = new TestRepo({
      seed: [
        ["edit-a.txt", "edit-a-head\n", "edit-a"],
        ["edit-b.txt", "edit-b-head\n", "edit-b"],
        ["delete-a.txt", "delete-a-head\n", "delete-a"],
        ["delete-b.txt", "delete-b-head\n", "delete-b"],
      ],
    });
    try {
      await r.open("edit", ["edit-a.txt"], { content: "edit-a-dirty\n" });
      await r.open("edit", ["edit-b.txt"], { content: "edit-b-dirty\n" });
      await r.open("delete", ["delete-a.txt"]);
      await r.open("delete", ["delete-b.txt"]);
      testGitBackend.drainCalls();

      const rev = await r.runSd(["revert", "-a"]);
      assert.equal(rev.status, 0, rev.stderr);
      const calls = testGitBackend.drainCalls();
      const typeCalls = calls.filter((args) => args[0] === "cat-file" && args[1] === "-t");
      assert.equal(
        typeCalls.length,
        0,
        `revert -a must not validate each restored path with cat-file -t; saw ${JSON.stringify(typeCalls)}`,
      );
      const batchCheckCalls = calls.filter((args) => args[0] === "cat-file" && args[1] === "--batch-check");
      assert.equal(
        batchCheckCalls.length,
        1,
        `revert -a must validate restore blobs with one cat-file --batch-check call; saw ${JSON.stringify(calls)}`,
      );
      assert.equal(r.readFile("edit-a.txt"), "edit-a-head\n");
      assert.equal(r.readFile("edit-b.txt"), "edit-b-head\n");
      assert.equal(r.readFile("delete-a.txt"), "delete-a-head\n");
      assert.equal(r.readFile("delete-b.txt"), "delete-b-head\n");
      assert.equal(openedFiles(await r.runSd(["opened", "-a"])).length, 0);
    } finally {
      r.destroy();
    }
  });

  it("revert -c <cl> only touches that CL's files", async () => {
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

describe("revert / empty CL pruning", () => {
  it("prunes an emptied named CL after reverting the last file from it", async () => {
    const r = new TestRepo({ seed: [["a.txt", "a\n", "first"]] });
    try {
      const sideCl = await r.newCl("side");
      await r.open("edit", ["a.txt"], { cl: sideCl, content: "A\n" });
      const rev = await r.runSd(["revert", "-c", sideCl, "a.txt"]);
      assert.equal(rev.status, 0, rev.stderr);

      const opened = /* SAFETY: asserted as { data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> }; }. */ JSON.parse((await r.runSd(["opened", "-a"])).stdout) as {
        data: { changelists: Array<{ cl: string; files: Array<{ path: string }> }> };
      };
      assert.equal(opened.data.changelists.some((c) => c.cl === sideCl), false, "emptied named CL should be pruned after revert");
    } finally {
      r.destroy();
    }
  });
});

describe("revert / errors", () => {
  it("revert of a file that isn't opened reports a clear error", async () => {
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
  it("revert handles file modified externally between sd edit and sd revert", async () => {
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
      assert.equal(r.readFile("a.txt"), "hello\n", "revert should restore the recorded have-revision for external-mod scenarios");
      assert.match(rev.stdout, /warning|stale|HEAD|reopen/i, "stale-head revert should explain the mismatch");
      const opened = openedFiles(await r.runSd(["opened", "-a"]));
      assert.ok(opened.some((f) => f.path === "a.txt"), "stale-head revert should be rediscovered by opened -a");
    } finally {
      r.destroy();
    }
  });
});
