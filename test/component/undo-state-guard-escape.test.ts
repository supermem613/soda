import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import path from "node:path";

import { fs } from "../../src/platform/hostFs.js";
import { readUndoHistory } from "../../src/journal/undo.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

function undoStack(repo: TestRepo): Array<{ eventId: string; command: string }> {
  return readUndoHistory(repoWorkspaceDir(repo.cwd)).undo.map((entry) => ({
    eventId: entry.eventId,
    command: entry.command,
  }));
}

describe("escaping the undo state guard", () => {
  // The state guard and the strict-LIFO guard are jointly unsatisfiable. Undoing
  // a submit needs a clean tree, cleaning the tree needs a mutating command, and
  // every mutating command takes the top of the stack, which puts the submit
  // further out of reach. Undoing the cleaning restores the dirt, so peeling the
  // stack loops forever. Folding the cleanup into the undo itself is the only
  // move that does not create an intervening entry.
  it("undoes a submit whose workspace was dirtied afterwards, without an intervening stack entry", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"], ["b.txt", "b1\n", "seed b"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      await repo.open("edit", ["b.txt"], { content: "b2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit we want to undo"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      const submitEntry = undoStack(repo).at(-1);
      assert.ok(submitEntry);
      assert.equal(submitEntry.command, "submit");
      const depth = undoStack(repo).length;

      fs.unlinkSync(path.join(repo.cwd, "b.txt"));

      const blocked = await repo.runSd(["undo", submitEntry.eventId]);
      assert.notEqual(blocked.status, 0, "a dirtied workspace must still refuse a plain undo");
      assert.match(blocked.stdout + blocked.stderr, /workspace changed after submit/);
      assert.match(blocked.stdout + blocked.stderr, /--stash-workspace-changes/);

      const forced = await repo.runSd(["undo", submitEntry.eventId, "--stash-workspace-changes"]);
      assert.equal(forced.status, 0, forced.stderr || forced.stdout);

      const stack = undoStack(repo);
      assert.equal(stack.length, depth - 1, "exactly one entry left the undo stack");
      assert.ok(
        stack.every((entry) => entry.eventId !== submitEntry.eventId),
        "the submit is no longer on the undo stack",
      );

      const payload = JSON.parse(forced.stdout) as { data: { stashedWorkspaceChanges: string | null } };
      assert.ok(payload.data.stashedWorkspaceChanges, "the stashed drift is reported to the caller");
      assert.match(forced.stderr, /set aside workspace changes/);
    } finally {
      repo.destroy();
    }
  });

  // The stash is the whole recovery story, so it must survive as reachable
  // history rather than being reclaimed as an orphan snapshot.
  it("keeps the stashed drift on disk and reachable after the move", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);
      const submitEntry = undoStack(repo).at(-1);
      assert.ok(submitEntry);

      repo.writeFile("drift.txt", "precious\n");
      const cl = await repo.newCl("named");
      const assign = await repo.runSd(["assign", "-c", cl, "drift.txt"]);
      assert.equal(assign.status, 0, assign.stderr || assign.stdout);
      const dirtyEntry = undoStack(repo).at(-1);
      assert.ok(dirtyEntry);
      assert.equal(dirtyEntry.command, "assign");

      fs.writeFileSync(path.join(repo.cwd, "a.txt"), "raw drift\n", "utf8");

      const forced = await repo.runSd(["undo", dirtyEntry.eventId, "--stash-workspace-changes"]);
      assert.equal(forced.status, 0, forced.stderr || forced.stdout);

      const moved = readUndoHistory(repoWorkspaceDir(repo.cwd)).redo.at(-1);
      assert.ok(moved, "the forced undo moved the entry onto the redo stack");
      assert.ok(moved.stash, "the moved entry records where its drift went");

      const stashDir = path.join(repoWorkspaceDir(repo.cwd), "journal", ...moved.stash.rel.split("/"));
      assert.equal(fs.existsSync(stashDir), true, "the stash directory is on disk");
      assert.equal(
        fs.readFileSync(path.join(stashDir, "worktree", "a.txt"), "utf8"),
        "raw drift\n",
        "the stash holds the exact drifted bytes",
      );
    } finally {
      repo.destroy();
    }
  });

  // The flag must not become a blanket override. A request for an entry that is
  // not the stack top still fails, because reaching past the top would leave
  // entries whose recorded before-state no longer describes anything.
  it("still refuses to reach past the top of the undo stack", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);
      const submitEntry = undoStack(repo).at(-1);
      assert.ok(submitEntry);

      repo.writeFile("later.txt", "later\n");
      const cl = await repo.newCl("named");
      const assign = await repo.runSd(["assign", "-c", cl, "later.txt"]);
      assert.equal(assign.status, 0, assign.stderr || assign.stdout);
      assert.equal(undoStack(repo).at(-1)?.command, "assign");

      const buried = await repo.runSd(["undo", submitEntry.eventId, "--stash-workspace-changes"]);
      assert.notEqual(buried.status, 0, "strict LIFO is not relaxed by the flag");
      assert.match(buried.stdout + buried.stderr, /does not match the next undoable event/);
    } finally {
      repo.destroy();
    }
  });

  // Without the flag nothing changes, so the safe default stays safe.
  it("reports on a dry run that the move would have to set changes aside", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"], ["b.txt", "b1\n", "seed b"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      await repo.open("edit", ["b.txt"], { content: "b2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);
      const submitEntry = undoStack(repo).at(-1);
      assert.ok(submitEntry);

      fs.unlinkSync(path.join(repo.cwd, "b.txt"));

      const preview = await repo.runSd(["undo", submitEntry.eventId, "--dry-run", "--stash-workspace-changes"]);
      assert.equal(preview.status, 0, preview.stderr || preview.stdout);
      const payload = JSON.parse(preview.stdout) as { data: { wouldStashWorkspaceChanges: boolean } };
      assert.equal(payload.data.wouldStashWorkspaceChanges, true);
      assert.equal(repo.exists("b.txt"), false, "a dry run restores nothing");
      assert.equal(undoStack(repo).at(-1)?.eventId, submitEntry.eventId, "a dry run moves nothing");
    } finally {
      repo.destroy();
    }
  });
});
