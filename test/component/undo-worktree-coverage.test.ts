import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import path from "node:path";
import { isRuntimeFunction, isRuntimeString } from "../../src/domain/runtime-type.js";

import { fs, getHostFs, setHostFs, type HostFs } from "../../src/platform/hostFs.js";
import { readUndoHistory } from "../../src/journal/undo.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

interface JournalOperation {
  eventId: string;
  command: string;
  undoable: boolean;
  undoReason?: string;
}

function journalOperations(stdout: string): JournalOperation[] {
  const json = /* SAFETY: asserted as { ok: boolean; data: { operations: JournalOperation[] } }. */ JSON.parse(stdout) as { ok: boolean; data: { operations: JournalOperation[] } };
  assert.equal(json.ok, true);
  return json.data.operations;
}

function undoStack(repo: TestRepo): Array<{ eventId: string; command: string }> {
  return readUndoHistory(repoWorkspaceDir(repo.cwd)).undo.map((entry) => ({
    eventId: entry.eventId,
    command: entry.command,
  }));
}

describe("undo coverage of raw worktree changes", () => {
  // The undo before-snapshot is written at begin, ahead of the context build
  // that mirrors raw worktree changes into pending. A file changed with plain
  // filesystem calls was therefore absent from the before snapshot but present
  // in the settled state a later undo reconstructs. That hid the change from the
  // state hash, so a command that only restored it looked like it changed
  // nothing, and it hid the bytes from the snapshot, so an undo could not put
  // them back.
  it("records a revert that restores a raw-deleted tracked file, and undo puts the deletion back", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"], ["b.txt", "b1\n", "seed b"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      await repo.open("edit", ["b.txt"], { content: "b2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      fs.unlinkSync(path.join(repo.cwd, "b.txt"));

      const revert = await repo.runSd(["revert", "-a"]);
      assert.equal(revert.status, 0, revert.stderr || revert.stdout);
      assert.equal(repo.readFile("b.txt"), "b2\n");

      const top = undoStack(repo).at(-1);
      assert.ok(top);
      assert.equal(top.command, "revert");

      const undo = await repo.runSd(["undo", top.eventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      assert.equal(repo.exists("b.txt"), false, "undoing the revert must restore the deletion");
    } finally {
      repo.destroy();
    }
  });

  // The deletion case is restored for free by the reset to HEAD. An edit is the
  // stronger case: putting it back requires the pre-command bytes to have been
  // captured into the snapshot, which only happens once the before snapshot is
  // settled after auto-discovery.
  it("records a revert that discards a raw edit, and undo puts the edited bytes back", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      fs.writeFileSync(path.join(repo.cwd, "a.txt"), "raw edit\n", "utf8");

      const revert = await repo.runSd(["revert", "a.txt"]);
      assert.equal(revert.status, 0, revert.stderr || revert.stdout);
      assert.equal(repo.readFile("a.txt"), "a2\n");

      const top = undoStack(repo).at(-1);
      assert.ok(top);
      assert.equal(top.command, "revert");

      const undo = await repo.runSd(["undo", top.eventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      assert.equal(repo.readFile("a.txt"), "raw edit\n", "undoing the revert must restore the discarded bytes");
    } finally {
      repo.destroy();
    }
  });

  // pending.json used to be stamped with a fresh updatedAt on every revert, even
  // for changelists the revert never touched, which minted an undo entry for a
  // command that changed nothing and buried the entry the user wanted. Two
  // independent fixes now cover this: the state hash ignores bookkeeping
  // timestamps, and revert no longer writes them for untouched changelists. The
  // second means the cheap semantic short-circuit fires first, before the
  // command pays for an after-snapshot write.
  it("records nothing for a revert that changes nothing", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      const submitEntry = undoStack(repo).at(-1);
      assert.ok(submitEntry);
      assert.equal(submitEntry.command, "submit");

      const revert = await repo.runSd(["revert", "-a"]);
      assert.equal(revert.status, 0, revert.stderr || revert.stdout);

      const revertOp = journalOperations((await repo.runSd(["journal", "-m", "30"])).stdout)
        .find((op) => op.command === "revert");
      assert.ok(revertOp, "expected the revert to appear in the journal");
      assert.equal(revertOp.undoable, false);
      // Either short-circuit is correct here; both report that nothing moved.
      assert.match(revertOp.undoReason ?? "", /state did not change/);

      const undoable = journalOperations((await repo.runSd(["journal", "undoable", "-m", "30"])).stdout);
      assert.equal(undoable.at(0)?.command, "submit");

      const top = undoStack(repo).at(-1);
      assert.ok(top);
      assert.equal(top.eventId, submitEntry.eventId, "the submit must stay on top of the undo stack");

      const undo = await repo.runSd(["undo", submitEntry.eventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
    } finally {
      repo.destroy();
    }
  });

  // Settling the before snapshot must not swallow real changelist work.
  it("records an assign that moves a file into a named changelist", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"]] });
    try {
      repo.writeFile("a.txt", "a2\n");
      const assign = await repo.runSd(["assign", "-c", "default", "a.txt"]);
      assert.equal(assign.status, 0, assign.stderr || assign.stdout);

      const cl = await repo.newCl("named");
      const move = await repo.runSd(["assign", "-c", cl, "a.txt"]);
      assert.equal(move.status, 0, move.stderr || move.stdout);

      const top = undoStack(repo).at(-1);
      assert.ok(top);
      assert.equal(top.command, "assign");
      assert.equal(repo.readPending().changelists[cl]?.files.length, 1);
    } finally {
      repo.destroy();
    }
  });

  // Settling the before snapshot can fail on a locked or unwritable snapshot
  // directory. Undo capture is forensic, so the command must still succeed, and
  // the operation must be reported as non-undoable rather than recorded against
  // a snapshot that may not describe any real state.
  it("keeps the command working and refuses to record when settling the before snapshot fails", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "a1\n", "seed a"]] });
    const memFs = getHostFs();
    try {
      await repo.open("edit", ["a.txt"], { content: "a2\n" });
      const submit = await repo.runSd(["submit", "-d", "the submit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      fs.writeFileSync(path.join(repo.cwd, "a.txt"), "raw edit\n", "utf8");

      const snapshotRoot = path.join(repo.workspaceRepoDir(), "journal", "undo", "snapshots");
      let injected = false;
      const failingFs = /* SAFETY: asserted as HostFs. */ new Proxy(memFs, {
        get(target, prop, _receiver) {
          const value = target[/* SAFETY: asserted as keyof typeof target. */ prop as keyof typeof target];
          if (!isRuntimeFunction(value)) {
            return value;
          }
          return (...args: unknown[]) => {
            // The begin snapshot write removes a directory that does not exist
            // yet, so the existsSync guard lets it through and only the settling
            // rewrite is hit.
            if (
              prop === "rmSync"
              && isRuntimeString(args[0])
              && path.resolve(args[0]).startsWith(`${path.resolve(snapshotRoot)}${path.sep}`)
              && path.basename(path.resolve(args[0])).endsWith("-before")
              && fs.existsSync(args[0])
              && !injected
            ) {
              injected = true;
              const error = /* SAFETY: asserted as NodeJS.ErrnoException. */ new Error("EACCES: injected undo settle failure") as NodeJS.ErrnoException;
              error.code = "EACCES";
              throw error;
            }
            return Function.prototype.apply.call(value, target, args);
          };
        },
      }) as HostFs;

      setHostFs(failingFs);
      const revert = await repo.runSd(["revert", "a.txt"]);
      setHostFs(memFs);

      assert.equal(injected, true, "the injected settle failure fired");
      assert.equal(revert.status, 0, revert.stderr || revert.stdout);
      assert.equal(repo.readFile("a.txt"), "a2\n", "the revert still did its job");

      const revertOp = journalOperations((await repo.runSd(["journal", "-m", "30"])).stdout)
        .find((op) => op.command === "revert");
      assert.ok(revertOp, "expected the revert to appear in the journal");
      assert.equal(revertOp.undoable, false);
      assert.match(revertOp.undoReason ?? "", /injected undo settle failure/);
    } finally {
      setHostFs(memFs);
      repo.destroy();
    }
  });
});
