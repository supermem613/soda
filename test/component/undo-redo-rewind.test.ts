import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { readUndoHistory } from "../../src/journal/undo.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

function rewindUndoEventId(repo: TestRepo): string | undefined {
  return readUndoHistory(repoWorkspaceDir(repo.cwd)).undo.find((entry) => entry.command === "rewind")?.eventId;
}

function rewindRedoEventId(repo: TestRepo): string | undefined {
  return readUndoHistory(repoWorkspaceDir(repo.cwd)).redo.find((entry) => entry.command === "rewind")?.eventId;
}

describe("undo/redo rewind coverage", () => {
  it("undoes and redoes a rewind by restoring and re-applying working-tree bytes", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "v1\n", "c1"]] });
    try {
      repo.writeFile("a.txt", "v2\n");
      repo.runGit(["add", "a.txt"]);
      repo.runGit(["commit", "-qm", "c2"]);

      const preRewind = repo.readFile("a.txt");
      assert.equal(preRewind, "v2\n");

      const rewind = await repo.runSd(["rewind", "-f", "a.txt@HEAD~1"]);
      assert.equal(rewind.status, 0, rewind.stderr || rewind.stdout);

      const postRewind = repo.readFile("a.txt");
      assert.equal(postRewind, "v1\n");
      assert.notEqual(postRewind, preRewind, "rewind must change the working-tree bytes");

      const undoId = rewindUndoEventId(repo);
      if (undoId) {
        const undo = await repo.runSd(["undo", undoId]);
        assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      }
      const afterUndo = repo.readFile("a.txt");
      assert.equal(afterUndo, preRewind, "after undo the rewound working-tree file bytes do not match the pre-rewind snapshot (rewind is not restored by undo).");

      const redoId = rewindRedoEventId(repo);
      if (redoId) {
        const redo = await repo.runSd(["redo", redoId]);
        assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      }
      const afterRedo = repo.readFile("a.txt");
      assert.equal(afterRedo, postRewind, "after redo the rewound working-tree file bytes must match the post-rewind state.");
    } finally {
      repo.destroy();
    }
  });

  it("round-trips a rewind that overwrites an uncommitted local edit", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "v1\n", "c1"]] });
    try {
      repo.writeFile("a.txt", "v2\n");
      repo.runGit(["add", "a.txt"]);
      repo.runGit(["commit", "-qm", "c2"]);

      // A raw local edit that never went through `sd edit` is only auto-discovered
      // into pending during the rewind command's own context build. It is distinct
      // from HEAD (v2) and from the rewind target (v1), so it exercises the settled
      // pre-command state that undo restores and redo must re-derive without seeing
      // phantom workspace drift.
      repo.writeFile("a.txt", "local\n");
      assert.equal(repo.readFile("a.txt"), "local\n");

      const rewind = await repo.runSd(["rewind", "-f", "a.txt@HEAD~1"]);
      assert.equal(rewind.status, 0, rewind.stderr || rewind.stdout);
      assert.equal(repo.readFile("a.txt"), "v1\n");

      const undoId = rewindUndoEventId(repo);
      assert.ok(undoId, "rewind over a local edit must record an undo event");
      const undo = await repo.runSd(["undo", undoId!]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      assert.equal(repo.readFile("a.txt"), "local\n", "undo must restore the pre-rewind local edit, not the HEAD bytes");

      const redoId = rewindRedoEventId(repo);
      assert.ok(redoId, "undo must record a redo event");
      const redo = await repo.runSd(["redo", redoId!]);
      assert.equal(redo.status, 0, "redo must re-apply the rewind over a local edit: " + (redo.stderr || redo.stdout));
      assert.equal(repo.readFile("a.txt"), "v1\n", "redo must re-apply the rewind");
    } finally {
      repo.destroy();
    }
  });

  it("preserves an unrelated raw edit across a rewind undo and redo", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "v1\n", "c1"], ["b.txt", "b1\n", "cb"]] });
    try {
      repo.writeFile("a.txt", "v2\n");
      repo.runGit(["add", "a.txt"]);
      repo.runGit(["commit", "-qm", "c2"]);

      // b.txt is edited raw and is never a rewind target. The rewind command's
      // context build auto-discovers it into pending, so the settled pre-command
      // state undo restores must carry b.txt's bytes even though rewind never
      // touches it. A git reset --hard during undo would otherwise drop them.
      repo.writeFile("b.txt", "b-local\n");

      const rewind = await repo.runSd(["rewind", "-f", "a.txt@HEAD~1"]);
      assert.equal(rewind.status, 0, rewind.stderr || rewind.stdout);
      assert.equal(repo.readFile("a.txt"), "v1\n");
      assert.equal(repo.readFile("b.txt"), "b-local\n", "rewind must not touch b.txt");

      const undoId = rewindUndoEventId(repo);
      assert.ok(undoId, "rewind must record an undo event");
      const undo = await repo.runSd(["undo", undoId!]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      assert.equal(repo.readFile("b.txt"), "b-local\n", "undo must preserve the unrelated raw edit b.txt");

      const redoId = rewindRedoEventId(repo);
      assert.ok(redoId, "undo must record a redo event");
      const redo = await repo.runSd(["redo", redoId!]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      assert.equal(repo.readFile("a.txt"), "v1\n", "redo must re-apply the rewind");
      assert.equal(repo.readFile("b.txt"), "b-local\n", "redo must preserve the unrelated raw edit b.txt");
    } finally {
      repo.destroy();
    }
  });
});
