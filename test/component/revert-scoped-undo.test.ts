import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { readUndoHistory, type UndoOperation } from "../../src/journal/undo.js";
import { fs } from "../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

function worktreeFiles(operation: UndoOperation): number {
  const manifest = JSON.parse(
    fs.readFileSync(path.join(operation.before.file, "manifest.json"), "utf8"),
  ) as { worktreeFiles: number };
  return manifest.worktreeFiles;
}

function latestRevert(repo: TestRepo): UndoOperation {
  const operation = readUndoHistory(repoWorkspaceDir(repo.cwd)).undo.at(-1);
  assert.ok(operation);
  assert.equal(operation.command, "revert");
  return operation;
}

function openedAction(stdout: string, filePath: string): string | undefined {
  const data = JSON.parse(stdout).data as {
    changelists: Array<{ files: Array<{ path: string; action: string }> }>;
  };
  return data.changelists.flatMap((changelist) => changelist.files)
    .find((file) => file.path === filePath)?.action;
}

describe("sd revert undo capture scope", () => {
  it("captures one explicit opened path without weakening bulk revert recovery", async () => {
    const repo = new TestRepo({
      seed: [
        ["a.txt", "a\n", "base a"],
        ["b.txt", "b\n", "base b"],
      ],
    });
    try {
      await repo.open("edit", ["a.txt"], { content: "A\n" });
      await repo.open("edit", ["b.txt"], { content: "B\n" });

      const targetedResult = await repo.runSd(["revert", "a.txt"]);
      assert.equal(targetedResult.status, 0, targetedResult.stderr || targetedResult.stdout);
      const targeted = latestRevert(repo);
      assert.equal(
        worktreeFiles(targeted),
        1,
        "one-file revert must capture only the worktree path it can mutate",
      );
      assert.deepEqual(targeted.worktreeExtra, ["a.txt"]);

      await repo.open("edit", ["a.txt"], { content: "A2\n" });
      const bulkResult = await repo.runSd(["revert", "-a"]);
      assert.equal(bulkResult.status, 0, bulkResult.stderr || bulkResult.stdout);
      const bulk = latestRevert(repo);
      assert.equal(
        worktreeFiles(bulk),
        2,
        "bulk revert must retain every pending worktree path for recovery",
      );
      assert.deepEqual(bulk.worktreeExtra?.sort(), ["a.txt", "b.txt"]);
    } finally {
      repo.destroy();
    }
  });

  it("keeps targeted add and delete reverts undoable and redoable", async () => {
    const repo = new TestRepo({ seed: [["tracked.txt", "base\n", "base"]] });
    try {
      await repo.open("add", ["added.txt"], { content: "added\n" });
      assert.equal((await repo.runSd(["revert", "added.txt"])).status, 0);
      assert.equal(repo.exists("added.txt"), false);

      const addUndo = latestRevert(repo).eventId;
      assert.equal((await repo.runSd(["undo", addUndo])).status, 0);
      assert.equal(repo.readFile("added.txt"), "added\n");
      assert.equal(openedAction((await repo.runSd(["opened"])).stdout, "added.txt"), "add");

      const addRedo = readUndoHistory(repoWorkspaceDir(repo.cwd)).redo.at(-1)?.eventId;
      assert.ok(addRedo);
      assert.equal((await repo.runSd(["redo", addRedo])).status, 0);
      assert.equal(repo.exists("added.txt"), false);

      await repo.open("delete", ["tracked.txt"]);
      assert.equal((await repo.runSd(["revert", "tracked.txt"])).status, 0);
      assert.equal(repo.readFile("tracked.txt"), "base\n");

      const deleteUndo = latestRevert(repo).eventId;
      assert.equal((await repo.runSd(["undo", deleteUndo])).status, 0);
      assert.equal(repo.exists("tracked.txt"), false);
      assert.equal(openedAction((await repo.runSd(["opened"])).stdout, "tracked.txt"), "delete");

      const deleteRedo = readUndoHistory(repoWorkspaceDir(repo.cwd)).redo.at(-1)?.eventId;
      assert.ok(deleteRedo);
      assert.equal((await repo.runSd(["redo", deleteRedo])).status, 0);
      assert.equal(repo.readFile("tracked.txt"), "base\n");
    } finally {
      repo.destroy();
    }
  });
});
