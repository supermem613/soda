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
  assert.equal(entry.command, "chunk");
  return entry.eventId;
}

function latestRedoEventId(repo: TestRepo): string {
  const history = readUndoHistory(repoWorkspaceDir(repo.cwd));
  const entry = history.redo.at(-1);
  assert.ok(entry);
  assert.equal(entry.command, "chunk");
  return entry.eventId;
}

describe("undo/redo chunk coverage", () => {
  it("undoes and redoes a chunk ownership move by restoring pending changelist state", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "l1\nl2\nl3\nl4\nl5\n", "init"]] });
    try {
      repo.writeFile("f.txt", "l1\nA\nl3\nB\nl5\n");
      const clA = await repo.newCl("cl-a");

      const preState = await captureState(repo, ["f.txt"]);
      assert.deepEqual(preState.files, { "f.txt": "l1\nA\nl3\nB\nl5\n" });

      const chunk = await repo.runSd(["chunk", "-c", clA, "f.txt:2-2"]);
      assert.equal(chunk.status, 0, chunk.stderr || chunk.stdout);

      const postState = await captureState(repo, ["f.txt"]);
      assert.deepEqual(postState.files, preState.files, "moving chunk ownership must not touch worktree content");
      assert.notDeepEqual(postState.opened, preState.opened, "assigning a chunk to cl-a must change pending changelist ownership");

      const undoId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);

      const afterUndo = await captureState(repo, ["f.txt"]);
      assert.deepEqual(afterUndo, preState, "undo must restore the pre-move changelist ownership exactly");

      const redoId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);

      const afterRedo = await captureState(repo, ["f.txt"]);
      assert.deepEqual(afterRedo, postState, "redo must reapply the chunk ownership move exactly");
    } finally {
      repo.destroy();
    }
  });

  it("undoes and redoes reassigning a chunk between changelists", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "l1\nl2\nl3\nl4\nl5\n", "init"]] });
    try {
      repo.writeFile("f.txt", "l1\nA\nl3\nB\nl5\n");
      const clA = await repo.newCl("cl-a");
      const clB = await repo.newCl("cl-b");

      const assignA = await repo.runSd(["chunk", "-c", clA, "f.txt:2-2"]);
      assert.equal(assignA.status, 0, assignA.stderr || assignA.stdout);

      const preState = await captureState(repo, ["f.txt"]);

      const reassign = await repo.runSd(["chunk", "-c", clB, "f.txt:2-2"]);
      assert.equal(reassign.status, 0, reassign.stderr || reassign.stdout);

      const postState = await captureState(repo, ["f.txt"]);
      assert.notDeepEqual(postState.opened, preState.opened, "reassigning the chunk must move it from cl-a to cl-b");

      const undoId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);

      const afterUndo = await captureState(repo, ["f.txt"]);
      assert.deepEqual(afterUndo, preState, "undo must return the chunk to cl-a");

      const redoId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);

      const afterRedo = await captureState(repo, ["f.txt"]);
      assert.deepEqual(afterRedo, postState, "redo must return the chunk to cl-b");
    } finally {
      repo.destroy();
    }
  });
});
