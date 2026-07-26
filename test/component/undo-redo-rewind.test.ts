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
});
