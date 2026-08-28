import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { readUndoHistory } from "../../src/journal/undo.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

interface OpenedChangelist {
  cl: string;
  description?: string;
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

function descriptionOwning(state: StateSnapshot, path: string): string {
  const changelist = state.opened.changelists.find((entry) => entry.files.some((file) => file.path === path));
  assert.ok(changelist, `expected a changelist owning ${path}`);
  return changelist.description ?? "";
}

function latestUndoEventId(repo: TestRepo): string {
  const history = readUndoHistory(repoWorkspaceDir(repo.cwd));
  const entry = history.undo.at(-1);
  assert.ok(entry);
  assert.equal(entry.command, "reword");
  return entry.eventId;
}

function latestRedoEventId(repo: TestRepo): string {
  const history = readUndoHistory(repoWorkspaceDir(repo.cwd));
  const entry = history.redo.at(-1);
  assert.ok(entry);
  assert.equal(entry.command, "reword");
  return entry.eventId;
}

describe("undo/redo reword coverage", () => {
  it("undoes and redoes a reword by restoring the changelist description", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "updated\n" });

      const first = await repo.runSd(["reword", "-c", "default", "-d", "first description"]);
      assert.equal(first.status, 0, first.stderr || first.stdout);

      const preState = await captureState(repo, ["a.txt"]);
      assert.equal(descriptionOwning(preState, "a.txt"), "first description");

      const second = await repo.runSd(["reword", "-c", "default", "-d", "second description"]);
      assert.equal(second.status, 0, second.stderr || second.stdout);

      const postState = await captureState(repo, ["a.txt"]);
      assert.equal(descriptionOwning(postState, "a.txt"), "second description");
      assert.notDeepEqual(postState.opened, preState.opened, "reword must change the pending changelist description");

      const undoId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);

      const afterUndo = await captureState(repo, ["a.txt"]);
      assert.equal(descriptionOwning(afterUndo, "a.txt"), "first description");
      assert.deepEqual(afterUndo, preState, "undo must restore the prior description exactly");

      const redoId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);

      const afterRedo = await captureState(repo, ["a.txt"]);
      assert.equal(descriptionOwning(afterRedo, "a.txt"), "second description");
      assert.deepEqual(afterRedo, postState, "redo must reapply the reworded description exactly");
    } finally {
      repo.destroy();
    }
  });

  it("undoes and redoes a reword of a named changelist description", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "c1"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "updated\n" });
      const assign = await repo.runSd(["assign", "-c", "feature", "a.txt"]);
      assert.equal(assign.status, 0, assign.stderr || assign.stdout);

      const first = await repo.runSd(["reword", "-c", "feature", "-d", "feature first"]);
      assert.equal(first.status, 0, first.stderr || first.stdout);

      const preState = await captureState(repo, ["a.txt"]);
      assert.equal(descriptionOwning(preState, "a.txt"), "feature first");

      const second = await repo.runSd(["reword", "-c", "feature", "-d", "feature second"]);
      assert.equal(second.status, 0, second.stderr || second.stdout);

      const postState = await captureState(repo, ["a.txt"]);
      assert.equal(descriptionOwning(postState, "a.txt"), "feature second");

      const undoId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);

      const afterUndo = await captureState(repo, ["a.txt"]);
      assert.deepEqual(afterUndo, preState, "undo must restore the named changelist description exactly");

      const redoId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);

      const afterRedo = await captureState(repo, ["a.txt"]);
      assert.deepEqual(afterRedo, postState, "redo must reapply the named changelist description exactly");
    } finally {
      repo.destroy();
    }
  });
});
