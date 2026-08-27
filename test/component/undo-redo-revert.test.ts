import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { readUndoHistory } from "../../src/journal/undo.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

interface OpenedChangelist {
  cl: string;
  files: Array<{ path: string; action?: string }>;
}

interface OpenedState {
  changelists: OpenedChangelist[];
}

interface StateSnapshot {
  files: Record<string, string>;
  opened: OpenedState;
}

function parseOpened(stdout: string): OpenedState {
  return /* SAFETY: asserted as OpenedState. */ JSON.parse(stdout).data as OpenedState;
}

function normalizeOpened(opened: OpenedState): OpenedState {
  return {
    changelists: opened.changelists
      .map((changelist) => ({
        ...changelist,
        files: changelist.files
          .map((file) => ({ ...file }))
          .sort((a, b) => a.path.localeCompare(b.path)),
      }))
      .sort((a, b) => a.cl.localeCompare(b.cl)),
  };
}

async function captureState(repo: TestRepo, paths: string[]): Promise<StateSnapshot> {
  const opened = normalizeOpened(parseOpened((await repo.runSd(["opened"])).stdout));
  const files = Object.fromEntries(paths.map((path) => [path, repo.readFile(path)]));
  return { files, opened };
}

function latestUndoEventId(repo: TestRepo): string {
  const history = readUndoHistory(repoWorkspaceDir(repo.cwd));
  const entry = history.undo.at(-1);
  assert.ok(entry);
  assert.equal(entry.command, "revert");
  return entry.eventId;
}

function latestRedoEventId(repo: TestRepo): string {
  const history = readUndoHistory(repoWorkspaceDir(repo.cwd));
  const entry = history.redo.at(-1);
  assert.ok(entry);
  assert.equal(entry.command, "revert");
  return entry.eventId;
}

describe("undo/redo revert coverage", () => {
  it("undoes and redoes a revert by restoring pending changelist and worktree state", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "v1\n", "init"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "v2\n" });
      const submit = await repo.runSd(["submit", "-d", "edit a"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);
      const submittedChange = String(JSON.parse(submit.stdout).data[0].submittedChange);

      const preState = await captureState(repo, ["a.txt"]);
      assert.deepEqual(preState.files, { "a.txt": "v2\n" });
      assert.deepEqual(preState.opened, { changelists: [] });

      const revert = await repo.runSd(["revert", submittedChange]);
      assert.equal(revert.status, 0, revert.stderr || revert.stdout);

      const postState = await captureState(repo, ["a.txt"]);
      assert.deepEqual(postState.files, { "a.txt": "v1\n" });
      assert.ok(postState.opened.changelists.some((changelist) => changelist.files.some((file) => file.path === "a.txt")));

      const undoId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);

      const afterUndo = await captureState(repo, ["a.txt"]);
      assert.deepEqual(afterUndo, preState);

      const redoId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);

      const afterRedo = await captureState(repo, ["a.txt"]);
      assert.deepEqual(afterRedo, postState);
    } finally {
      repo.destroy();
    }
  });

  it("undoes and redoes an opened-file revert by restoring pending edit state", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "init"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "updated\n" });
      const preState = await captureState(repo, ["a.txt"]);
      assert.deepEqual(preState.files, { "a.txt": "updated\n" });
      assert.ok(preState.opened.changelists.some((changelist) => changelist.files.some((file) => file.path === "a.txt")));

      const revert = await repo.runSd(["revert", "a.txt"]);
      assert.equal(revert.status, 0, revert.stderr || revert.stdout);

      const postState = await captureState(repo, ["a.txt"]);
      assert.deepEqual(postState.files, { "a.txt": "base\n" });
      assert.deepEqual(postState.opened, { changelists: [] });

      const undoId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);

      const afterUndo = await captureState(repo, ["a.txt"]);
      assert.deepEqual(afterUndo, preState);

      const redoId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);

      const afterRedo = await captureState(repo, ["a.txt"]);
      assert.deepEqual(afterRedo, postState);
    } finally {
      repo.destroy();
    }
  });

  it("undoes and redoes a revert-all by restoring all pending edit state", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base-a\n", "init"], ["b.txt", "base-b\n", "init"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "updated-a\n" });
      await repo.open("edit", ["b.txt"], { content: "updated-b\n" });
      const preState = await captureState(repo, ["a.txt", "b.txt"]);
      assert.deepEqual(preState.files, { "a.txt": "updated-a\n", "b.txt": "updated-b\n" });
      assert.equal(preState.opened.changelists.length, 1);

      const revert = await repo.runSd(["revert", "-a"]);
      assert.equal(revert.status, 0, revert.stderr || revert.stdout);

      const postState = await captureState(repo, ["a.txt", "b.txt"]);
      assert.deepEqual(postState.files, { "a.txt": "base-a\n", "b.txt": "base-b\n" });
      assert.deepEqual(postState.opened, { changelists: [] });

      const undoId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);

      const afterUndo = await captureState(repo, ["a.txt", "b.txt"]);
      assert.deepEqual(afterUndo, preState);

      const redoId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);

      const afterRedo = await captureState(repo, ["a.txt", "b.txt"]);
      assert.deepEqual(afterRedo, postState);
    } finally {
      repo.destroy();
    }
  });
});
