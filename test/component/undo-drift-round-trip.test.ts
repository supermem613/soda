import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import path from "node:path";

import { fs } from "../../src/platform/hostFs.js";
import { readUndoHistory } from "../../src/journal/undo.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

interface OpenedData {
  changelists: Array<{ cl: string; files: Array<{ path: string; action?: string }> }>;
}

function undoStack(repo: TestRepo): Array<{ eventId: string; command: string }> {
  return readUndoHistory(repoWorkspaceDir(repo.cwd)).undo.map((entry) => ({
    eventId: entry.eventId,
    command: entry.command,
  }));
}

/**
 * The user-visible workspace: worktree contents plus what `sd opened` reports.
 * `sd opened` is read-only and never persists auto-discovery, so comparing the
 * raw pending file against a pre-command baseline reports a difference that the
 * user would never see. Auto-discovery derives this view from the worktree
 * either way, so it is stable across that boundary.
 */
async function visibleState(repo: TestRepo, paths: string[]): Promise<string> {
  const files = Object.fromEntries(paths.map((rel) => [rel, repo.exists(rel) ? repo.readFile(rel) : null]));
  const out = await repo.runSd(["opened"]);
  const data = /* SAFETY: asserted as OpenedData. */ JSON.parse(out.stdout).data as OpenedData;
  const opened = data.changelists
    .map((cl) => [cl.cl, cl.files.map((file) => `${file.path}:${file.action ?? "?"}`).sort()])
    .sort();
  return JSON.stringify({ files, opened });
}

describe("undo and redo across a dirtied workspace", () => {
  // The state guard and the strict-LIFO guard are jointly unsatisfiable: undoing
  // needs a clean tree, cleaning needs a mutating command, and every mutating
  // command takes the stack top. Folding the capture into the move is the only
  // escape that creates no intervening entry.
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

      const undone = await repo.runSd(["undo", submitEntry.eventId]);
      assert.equal(undone.status, 0, undone.stderr || undone.stdout);

      const stack = undoStack(repo);
      assert.equal(stack.length, depth - 1, "exactly one entry left the undo stack");
      assert.ok(
        stack.every((entry) => entry.eventId !== submitEntry.eventId),
        "the submit is no longer on the undo stack",
      );

      const payload = /* SAFETY: asserted as { data: { stashedWorkspaceChanges: string | null } }. */ JSON.parse(undone.stdout) as { data: { stashedWorkspaceChanges: string | null } };
      assert.ok(payload.data.stashedWorkspaceChanges, "the set-aside drift is reported to the caller");
      assert.match(undone.stderr, /set aside workspace changes/);
      assert.match(undone.stderr, /sd redo/, "the notice names the command that brings them back");
    } finally {
      repo.destroy();
    }
  });

  // The whole point of attaching drift to the moved entry: redo restores the
  // state the workspace actually held, not the operation's after image.
  it("restores the drift on redo, so the pair is an exact round trip", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"], ["b.txt", "b1\n", "seed b"]] });
    const paths = ["a.txt", "b.txt", "c.txt"];
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      await repo.open("edit", ["b.txt"], { content: "b2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);
      const submitId = undoStack(repo).at(-1)?.eventId;
      assert.ok(submitId);

      // Three kinds of drift at once, all made with raw filesystem calls.
      fs.writeFileSync(path.join(repo.cwd, "a.txt"), "raw drift\n", "utf8");
      fs.unlinkSync(path.join(repo.cwd, "b.txt"));
      fs.writeFileSync(path.join(repo.cwd, "c.txt"), "new file\n", "utf8");
      const before = await visibleState(repo, paths);

      const undone = await repo.runSd(["undo", submitId]);
      assert.equal(undone.status, 0, undone.stderr || undone.stdout);
      assert.equal(repo.readFile("a.txt"), "a2\n", "the undo really did move the workspace");
      assert.equal(repo.exists("c.txt"), false);

      const redoId = readUndoHistory(repoWorkspaceDir(repo.cwd)).redo.at(-1)?.eventId;
      assert.ok(redoId);
      const redone = await repo.runSd(["redo", redoId]);
      assert.equal(redone.status, 0, redone.stderr || redone.stdout);

      assert.equal(await visibleState(repo, paths), before, "redo restores the exact pre-undo workspace");
      assert.equal(repo.readFile("a.txt"), "raw drift\n");
      assert.equal(repo.exists("b.txt"), false);
      assert.equal(repo.readFile("c.txt"), "new file\n");
    } finally {
      repo.destroy();
    }
  });

  it("stays exact across repeated undo and redo cycles", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"]] });
    const paths = ["a.txt"];
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);
      const submitId = undoStack(repo).at(-1)?.eventId;
      assert.ok(submitId);

      fs.writeFileSync(path.join(repo.cwd, "a.txt"), "raw drift\n", "utf8");
      const before = await visibleState(repo, paths);

      for (let cycle = 0; cycle < 3; cycle += 1) {
        const undone = await repo.runSd(["undo", submitId]);
        assert.equal(undone.status, 0, `cycle ${cycle} undo: ${undone.stderr || undone.stdout}`);
        const redoId = readUndoHistory(repoWorkspaceDir(repo.cwd)).redo.at(-1)?.eventId;
        assert.ok(redoId);
        const redone = await repo.runSd(["redo", redoId]);
        assert.equal(redone.status, 0, `cycle ${cycle} redo: ${redone.stderr || redone.stdout}`);
        assert.equal(await visibleState(repo, paths), before, `cycle ${cycle} did not round trip`);
      }
    } finally {
      repo.destroy();
    }
  });

  // Drift is the user's uncommitted work. Recording a new operation invalidates
  // the redo entry it rode in on, but not the work itself, so it has to survive
  // into the retained stash list rather than being reclaimed with the entry.
  it("retains set-aside drift after a later command clears the redo stack", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);
      const submitId = undoStack(repo).at(-1)?.eventId;
      assert.ok(submitId);

      fs.writeFileSync(path.join(repo.cwd, "a.txt"), "precious drift\n", "utf8");
      const undone = await repo.runSd(["undo", submitId]);
      assert.equal(undone.status, 0, undone.stderr || undone.stdout);

      // Any recorded operation clears the redo stack.
      repo.writeFile("later.txt", "later\n");
      const cl = await repo.newCl("later work");
      const assign = await repo.runSd(["assign", "-c", cl, "later.txt"]);
      assert.equal(assign.status, 0, assign.stderr || assign.stdout);

      const history = readUndoHistory(repoWorkspaceDir(repo.cwd));
      assert.equal(history.redo.length, 0, "the redo entry is correctly gone");
      const retained = history.stashes ?? [];
      assert.equal(retained.length, 1, "the drift it was holding is retained");
      assert.equal(retained[0]?.command, "submit");

      const stashDir = path.join(repoWorkspaceDir(repo.cwd), "journal", ...retained[0]!.stash.rel.split("/"));
      assert.equal(fs.existsSync(stashDir), true, "the retained stash is still on disk");
      assert.equal(
        fs.readFileSync(path.join(stashDir, "worktree", "a.txt"), "utf8"),
        "precious drift\n",
        "the retained stash holds the exact drifted bytes",
      );
    } finally {
      repo.destroy();
    }
  });

  // The flag is gone, but strict LIFO is not. Reaching past the stack top would
  // leave entries whose recorded before-state no longer describes anything.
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

      const buried = await repo.runSd(["undo", submitEntry.eventId]);
      assert.notEqual(buried.status, 0, "strict LIFO is still enforced");
      assert.match(buried.stdout + buried.stderr, /does not match the next undoable event/);
    } finally {
      repo.destroy();
    }
  });

  it("reports on a dry run that the move would set changes aside, without moving anything", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"], ["b.txt", "b1\n", "seed b"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      await repo.open("edit", ["b.txt"], { content: "b2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);
      const submitEntry = undoStack(repo).at(-1);
      assert.ok(submitEntry);

      fs.unlinkSync(path.join(repo.cwd, "b.txt"));

      const preview = await repo.runSd(["undo", submitEntry.eventId, "-n"]);
      assert.equal(preview.status, 0, preview.stderr || preview.stdout);
      const payload = /* SAFETY: asserted as { data: { wouldStashWorkspaceChanges: boolean } }. */ JSON.parse(preview.stdout) as { data: { wouldStashWorkspaceChanges: boolean } };
      assert.equal(payload.data.wouldStashWorkspaceChanges, true);
      assert.equal(repo.exists("b.txt"), false, "a dry run restores nothing");
      assert.equal(undoStack(repo).at(-1)?.eventId, submitEntry.eventId, "a dry run moves nothing");
    } finally {
      repo.destroy();
    }
  });
});
