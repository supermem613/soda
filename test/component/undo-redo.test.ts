import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { readUndoHistory } from "../../src/journal/undo.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

interface Envelope<T> {
  ok: boolean;
  command: string;
  data: T;
}

function parseEnvelope<T>(stdout: string): Envelope<T> {
  return JSON.parse(stdout) as Envelope<T>;
}

function latestUndoEventId(repo: TestRepo): string {
  const history = readUndoHistory(repoWorkspaceDir(repo.cwd));
  const eventId = history.undo.at(-1)?.eventId;
  assert.ok(eventId);
  return eventId;
}

function latestRedoEventId(repo: TestRepo): string {
  const history = readUndoHistory(repoWorkspaceDir(repo.cwd));
  const eventId = history.redo.at(-1)?.eventId;
  assert.ok(eventId);
  return eventId;
}

describe("undo/redo operation history", () => {
  it("undoes and redoes a submitted changelist by restoring HEAD and pending state", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      const submitted = await repo.runSd(["submit", "-d", "edit a"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);

      const undoEventId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoEventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      const undoEnvelope = parseEnvelope<{ command: string; eventId: string; dryRun?: boolean }>(undo.stdout);
      assert.equal(undoEnvelope.command, "undo");
      assert.equal(undoEnvelope.data.command, "submit");
      assert.equal(undoEnvelope.data.eventId, undoEventId);
      assert.equal(undoEnvelope.data.dryRun, false);
      assert.equal(repo.readFile("a.txt"), "pending\n");
      const openedAfterUndo = parseEnvelope<{ changelists: Array<{ files: Array<{ path: string }> }> }>((await repo.runSd(["opened"])).stdout);
      assert.ok(openedAfterUndo.data.changelists.some((cl) => cl.files.some((file) => file.path === "a.txt")));

      const redoEventId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoEventId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      const redoEnvelope = parseEnvelope<{ command: string; eventId: string; dryRun?: boolean }>(redo.stdout);
      assert.equal(redoEnvelope.command, "redo");
      assert.equal(redoEnvelope.data.command, "submit");
      assert.equal(redoEnvelope.data.eventId, redoEventId);
      assert.equal(redoEnvelope.data.dryRun, false);
      assert.equal(repo.readFile("a.txt"), "pending\n");
      const statusAfterRedo = parseEnvelope<{ summary: { clean: boolean; opened: number } }>((await repo.runSd(["status"])).stdout);
      assert.equal(statusAfterRedo.data.summary.clean, true);
      assert.equal(statusAfterRedo.data.summary.opened, 0);
    } finally {
      repo.destroy();
    }
  });

  it("undoes and redoes a direct tracked-file submit discovered during context build", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      repo.writeFile("a.txt", "raw pending\n");
      const submitted = await repo.runSd(["submit", "-d", "raw edit"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);

      const undoEventId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoEventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      assert.equal(repo.readFile("a.txt"), "raw pending\n");
      const openedAfterUndo = parseEnvelope<{ changelists: Array<{ files: Array<{ path: string }> }> }>((await repo.runSd(["opened"])).stdout);
      assert.ok(openedAfterUndo.data.changelists.some((cl) => cl.files.some((file) => file.path === "a.txt")));

      const redoEventId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoEventId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      assert.equal(repo.readFile("a.txt"), "raw pending\n");
      const openedAfterRedo = parseEnvelope<{ changelists: Array<{ files: Array<{ path: string }> }> }>((await repo.runSd(["opened"])).stdout);
      assert.equal(
        openedAfterRedo.data.changelists.some((cl) => cl.files.some((file) => file.path === "a.txt")),
        false,
      );
    } finally {
      repo.destroy();
    }
  });

  it("undoes and redoes changelist metadata operations", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      const moved = await repo.runSd(["assign", "-c", "feature", "a.txt"]);
      assert.equal(moved.status, 0, moved.stderr || moved.stdout);

      const undoEventId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoEventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      let opened = parseEnvelope<{ changelists: Array<{ cl: string; files: Array<{ path: string }> }> }>((await repo.runSd(["opened"])).stdout);
      assert.ok(opened.data.changelists.some((cl) => cl.cl === "default" && cl.files.some((file) => file.path === "a.txt")));

      const redoEventId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoEventId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      opened = parseEnvelope<{ changelists: Array<{ cl: string; files: Array<{ path: string }> }> }>((await repo.runSd(["opened"])).stdout);
      assert.ok(opened.data.changelists.some((cl) => cl.cl === "feature" && cl.files.some((file) => file.path === "a.txt")));
    } finally {
      repo.destroy();
    }
  });

  it("undoes and redoes submit protection metadata", async () => {
    const undoRepo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const cl = "feature";
      assert.equal((await undoRepo.runSd(["change", cl])).status, 0);
      await undoRepo.open("edit", ["a.txt"], { cl, content: "pending\n" });
      const blocked = await undoRepo.runSd(["change", "--block-submit", cl, "-m", "protect"]);
      assert.equal(blocked.status, 0, blocked.stderr || blocked.stdout);

      const undoEventId = latestUndoEventId(undoRepo);
      const undo = await undoRepo.runSd(["undo", undoEventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      const submit = await undoRepo.runSd(["submit", "-c", cl, "-d", "submit after undo"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);
    } finally {
      undoRepo.destroy();
    }

    const redoRepo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const cl = "feature";
      assert.equal((await redoRepo.runSd(["change", cl])).status, 0);
      await redoRepo.open("edit", ["a.txt"], { cl, content: "pending\n" });
      const blocked = await redoRepo.runSd(["change", "--block-submit", cl, "-m", "protect"]);
      assert.equal(blocked.status, 0, blocked.stderr || blocked.stdout);

      const undoEventId = latestUndoEventId(redoRepo);
      const undo = await redoRepo.runSd(["undo", undoEventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      const redoEventId = latestRedoEventId(redoRepo);
      const redo = await redoRepo.runSd(["redo", redoEventId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);

      const status = parseEnvelope<{ summary: { blockedSubmit: string[] } }>((await redoRepo.runSd(["status"])).stdout);
      assert.ok(status.data.summary.blockedSubmit.includes(cl), "expected redo to restore submit protection");
      const submit = await redoRepo.runSd(["submit", "-c", cl, "-d", "blocked after redo"]);
      assert.notEqual(submit.status, 0, "submit must fail after redo restores submit protection");
    } finally {
      redoRepo.destroy();
    }
  });

  it("undoes and redoes stream switches", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const switched = await repo.runSd(["stream", "feature"]);
      assert.equal(switched.status, 0, switched.stderr || switched.stdout);

      const undoEventId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoEventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      let streams = parseEnvelope<{ name: string; current: boolean }[]>((await repo.runSd(["stream"])).stdout);
      assert.ok(streams.data.some((stream) => stream.name === "default" && stream.current));

      const redoEventId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoEventId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      streams = parseEnvelope<{ name: string; current: boolean }[]>((await repo.runSd(["stream"])).stdout);
      assert.ok(streams.data.some((stream) => stream.name === "feature" && stream.current));
    } finally {
      repo.destroy();
    }
  });

  it("undoes and redoes shelf operations", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });

      const shelved = await repo.runSd(["shelf", "save", "default"]);
      assert.equal(shelved.status, 0, shelved.stderr || shelved.stdout);

      const listAfterSave = parseEnvelope<Array<{ id: string; sourceCl: string; fileCount: number; description: string }>>((await repo.runSd(["shelf", "list"])).stdout);
      assert.ok(listAfterSave.data.some((entry) => entry.sourceCl === "default" && entry.fileCount > 0));

      const undoEventId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoEventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      const undoEnvelope = parseEnvelope<{ command: string; eventId: string; dryRun?: boolean }>(undo.stdout);
      assert.equal(undoEnvelope.command, "undo");
      assert.equal(undoEnvelope.data.command, "shelf");
      assert.equal(undoEnvelope.data.eventId, undoEventId);
      assert.equal(undoEnvelope.data.dryRun, false);
      const listAfterUndo = parseEnvelope<Array<{ id: string; sourceCl: string; fileCount: number; description: string }>>((await repo.runSd(["shelf", "list"])).stdout);
      assert.equal(
        listAfterUndo.data.some((entry) => entry.sourceCl === "default"),
        false,
        "undo of a one-way save must remove the shelf, not leave it behind",
      );
      const openedAfterUndo = parseEnvelope<{ changelists: Array<{ cl: string; files: Array<{ path: string }> }> }>((await repo.runSd(["opened"])).stdout);
      assert.ok(
        openedAfterUndo.data.changelists.some((c) => c.cl === "default" && c.files.some((f) => f.path === "a.txt")),
        "undo must restore the shelved CL back to pending",
      );
      assert.equal(repo.readFile("a.txt"), "pending\n", "undo must restore the shelved working-tree edit");

      const redoEventId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoEventId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      const redoEnvelope = parseEnvelope<{ command: string; eventId: string; dryRun?: boolean }>(redo.stdout);
      assert.equal(redoEnvelope.command, "redo");
      assert.equal(redoEnvelope.data.command, "shelf");
      assert.equal(redoEnvelope.data.eventId, redoEventId);
      assert.equal(redoEnvelope.data.dryRun, false);
      const listAfterRedo = parseEnvelope<Array<{ id: string; sourceCl: string; fileCount: number; description: string }>>((await repo.runSd(["shelf", "list"])).stdout);
      assert.ok(listAfterRedo.data.some((entry) => entry.sourceCl === "default" && entry.fileCount > 0), "expected shelf to be recreated after redo");
      const idAfterRedo = listAfterRedo.data.find((entry) => entry.sourceCl === "default")?.id;
      assert.ok(idAfterRedo, "expected shelf id after redo");
      const showAfterRedo = parseEnvelope<Array<{ id: string; sourceCl: string; path: string; action: string; type: string }>>((await repo.runSd(["shelf", "show", idAfterRedo])).stdout);
      assert.ok(showAfterRedo.data.some((entry) => entry.path === "a.txt"));

      const deleted = await repo.runSd(["shelf", "delete", idAfterRedo]);
      assert.equal(deleted.status, 0, deleted.stderr || deleted.stdout);

      const undoDeleteEventId = latestUndoEventId(repo);
      const undoDelete = await repo.runSd(["undo", undoDeleteEventId]);
      assert.equal(undoDelete.status, 0, undoDelete.stderr || undoDelete.stdout);
      const listAfterUndoDelete = parseEnvelope<Array<{ id: string; sourceCl: string; fileCount: number; description: string }>>((await repo.runSd(["shelf", "list"])).stdout);
      assert.ok(listAfterUndoDelete.data.some((entry) => entry.sourceCl === "default" && entry.fileCount > 0), "expected shelve to reappear after undoing delete");
      const idAfterUndoDelete = listAfterUndoDelete.data.find((entry) => entry.sourceCl === "default")?.id;
      assert.ok(idAfterUndoDelete, "expected shelf id after undoing delete");
      const showAfterUndoDelete = parseEnvelope<Array<{ id: string; sourceCl: string; path: string; action: string; type: string }>>((await repo.runSd(["shelf", "show", idAfterUndoDelete])).stdout);
      assert.ok(showAfterUndoDelete.data.some((entry) => entry.path === "a.txt"));

      const redoDeleteEventId = latestRedoEventId(repo);
      const redoDelete = await repo.runSd(["redo", redoDeleteEventId]);
      assert.equal(redoDelete.status, 0, redoDelete.stderr || redoDelete.stdout);
      const listAfterRedoDelete = parseEnvelope<Array<{ id: string; sourceCl: string; fileCount: number; description: string }>>((await repo.runSd(["shelf", "list"])).stdout);
      assert.equal(listAfterRedoDelete.data.some((entry) => entry.sourceCl === "default"), false, "expected shelf to be removed again after redo");
      const showAfterRedoDelete = await repo.runSd(["shelf", "show", idAfterUndoDelete]);
      assert.equal(showAfterRedoDelete.status, 1, showAfterRedoDelete.stderr || showAfterRedoDelete.stdout);
    } finally {
      repo.destroy();
    }
  });

  it("supports event-specific dry-run previews", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      const submitted = await repo.runSd(["submit", "-d", "edit dry-run"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);

      const beforeContent = repo.readFile("a.txt");
      const historyBefore = readUndoHistory(repoWorkspaceDir(repo.cwd));
      const undoEventId = historyBefore.undo.at(-1)?.eventId;
      assert.ok(undoEventId);

      const dryRun = await repo.runSd(["undo", undoEventId, "--dry-run"]);
      assert.equal(dryRun.status, 0, dryRun.stderr || dryRun.stdout);
      const dryRunEnvelope = parseEnvelope<{ command: string; eventId: string; dryRun: boolean }>(dryRun.stdout);
      assert.equal(dryRunEnvelope.command, "undo");
      assert.equal(dryRunEnvelope.data.command, "submit");
      assert.equal(dryRunEnvelope.data.eventId, undoEventId);
      assert.equal(dryRunEnvelope.data.dryRun, true);
      assert.equal(repo.readFile("a.txt"), beforeContent);

      const historyAfter = readUndoHistory(repoWorkspaceDir(repo.cwd));
      assert.equal(historyAfter.undo.length, historyBefore.undo.length);
      assert.equal(historyAfter.redo.length, historyBefore.redo.length);
    } finally {
      repo.destroy();
    }
  });

  it("read-only commands preserve redo history", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      const submitted = await repo.runSd(["submit", "-d", "edit a"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);

      const undoEventId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoEventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);

      const readCommands = [
        { args: ["opened"], expectedStatus: 0 },
        { args: ["status"], expectedStatus: 0 },
        { args: ["schema"], expectedStatus: 0 },
        { args: ["doctor"], expectedStatus: 0 },
        { args: ["files", "a.txt"], expectedStatus: 0 },
        { args: ["print", "a.txt"], expectedStatus: 0 },
        { args: ["history"], expectedStatus: 0 },
      ] as const;

      for (const { args, expectedStatus } of readCommands) {
        const result = await repo.runSd([...args]);
        assert.equal(result.status, expectedStatus, `${args.join(" ")} failed: ${result.stderr || result.stdout}`);
      }

      const redoEventId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoEventId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      const redoEnvelope = parseEnvelope<{ command: string; eventId: string; dryRun?: boolean }>(redo.stdout);
      assert.equal(redoEnvelope.command, "redo");
      assert.equal(redoEnvelope.data.command, "submit");
      assert.equal(redoEnvelope.data.eventId, redoEventId);
      assert.equal(redoEnvelope.data.dryRun, false);
    } finally {
      repo.destroy();
    }
  });

  // Undo no longer refuses when the workspace has moved on. It sets the newer
  // state aside and redo brings it back, so the pair is a round trip rather than
  // a discard. The unrelated edit to b.txt is the interesting part: it was never
  // touched by the submit, and it must survive the trip intact.
  it("sets newer workspace state aside on undo and restores it on redo", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"], ["b.txt", "base\n", "base b"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      const submitted = await repo.runSd(["submit", "-d", "edit a"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);

      repo.writeFile("b.txt", "newer\n");
      const undoEventId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoEventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      const envelope = parseEnvelope<{ stashedWorkspaceChanges: string | null }>(undo.stdout);
      assert.equal(envelope.ok, true);
      assert.ok(envelope.data.stashedWorkspaceChanges, "the newer state was set aside, not discarded");
      assert.equal(repo.readFile("b.txt"), "base\n", "the undo really did move the workspace back");

      const redoEventId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoEventId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      assert.equal(repo.readFile("a.txt"), "pending\n");
      assert.equal(repo.readFile("b.txt"), "newer\n", "the unrelated newer edit came back");
    } finally {
      repo.destroy();
    }
  });

});
