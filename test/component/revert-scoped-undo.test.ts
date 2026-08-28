import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { readUndoHistory, type UndoOperation } from "../../src/journal/undo.js";
import { fs } from "../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

function worktreeFiles(operation: UndoOperation): number {
  const manifest = /* SAFETY: asserted as { worktreeFiles: number }. */ JSON.parse(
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
  const data = /* SAFETY: asserted as { changelists: Array<{ files: Array<{ path: string; action: string }> }>; }. */ JSON.parse(stdout).data as {
    changelists: Array<{ files: Array<{ path: string; action: string }> }>;
  };
  return data.changelists.flatMap((changelist) => changelist.files)
    .find((file) => file.path === filePath)?.action;
}

describe("sd revert undo capture scope", () => {
  it("uses the known-opened-target context path for an explicit file", async () => {
    const repo = new TestRepo({
      seed: [
        ["a.txt", "a\n", "base a"],
        ["b.txt", "b\n", "base b"],
      ],
    });
    try {
      await repo.open("edit", ["a.txt"], { content: "A\n" });
      await repo.open("edit", ["b.txt"], { content: "B\n" });

      const result = await repo.runSdRaw(["revert", "a.txt", "-z"]);
      assert.equal(result.status, 0, result.stderr || result.stdout);
      assert.equal(repo.readFile("a.txt"), "a\n");
      assert.equal(repo.readFile("b.txt"), "B\n");

      const perfDir = path.join(repoWorkspaceDir(repo.cwd), "perf");
      const reports = fs.readdirSync(perfDir);
      assert.equal(reports.length, 1, reports.join(","));
      const report = /* SAFETY: asserted as { events: Array<{ name: string; payload?: { mode?: string; staleOpenedMode?: string; targetCount?: number }; }>; }. */ JSON.parse(fs.readFileSync(path.join(perfDir, reports[0]), "utf8")) as {
        events: Array<{
          name: string;
          payload?: { mode?: string; staleOpenedMode?: string; targetCount?: number };
        }>;
      };
      const discovery = report.events.find((event) => event.name === "runtime:auto-discovery");
      assert.deepEqual(discovery?.payload, {
        mode: "discovered-unknown-worktree-changes",
        staleOpenedMode: "scoped-known-opened-targets",
        targetCount: 1,
      });
    } finally {
      repo.destroy();
    }
  });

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

  it("preserves unrelated raw worktree changes across targeted undo and redo", async () => {
    const repo = new TestRepo({
      seed: [
        ["a.txt", "a\n", "base a"],
        ["b.txt", "b\n", "base b"],
      ],
    });
    try {
      await repo.open("edit", ["a.txt"], { content: "A\n" });
      repo.writeFile("b.txt", "raw B\n");

      assert.equal((await repo.runSd(["revert", "a.txt"])).status, 0);
      assert.equal(repo.readFile("a.txt"), "a\n", "revert must restore target");
      assert.equal(repo.readFile("b.txt"), "raw B\n");

      const operation = latestRevert(repo);
      assert.equal(
        fs.readFileSync(path.join(operation.after.file, "worktree", "a.txt"), "utf8"),
        "a\n",
        "after snapshot must contain the reverted target bytes",
      );
      const undoId = operation.eventId;
      assert.equal((await repo.runSd(["undo", undoId])).status, 0);
      assert.equal(repo.readFile("a.txt"), "A\n", "undo must restore target edit");
      assert.equal(repo.readFile("b.txt"), "raw B\n");

      const redoOperation = readUndoHistory(repoWorkspaceDir(repo.cwd)).redo.at(-1);
      assert.ok(redoOperation);
      assert.deepEqual(redoOperation.worktreeExtra, ["a.txt"]);
      assert.equal(redoOperation.stash, undefined);
      assert.equal((await repo.runSd(["redo", redoOperation.eventId])).status, 0);
      assert.equal(repo.readFile("a.txt"), "a\n", "redo must reapply target revert");
      assert.equal(repo.readFile("b.txt"), "raw B\n");
    } finally {
      repo.destroy();
    }
  });
});
