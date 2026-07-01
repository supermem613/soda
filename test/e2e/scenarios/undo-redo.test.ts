import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";

import { journalDir } from "../../../src/journal/paths.js";
import { readUndoHistory } from "../../../src/journal/undo.js";
import { repoWorkspaceDir } from "../../../src/workspace/paths.js";
import { TestRepo } from "../harness.js";

interface Envelope<T> {
  ok: boolean;
  command: string;
  data: T;
}

function parseEnvelope<T>(stdout: string): Envelope<T> {
  return JSON.parse(stdout) as Envelope<T>;
}

describe("undo/redo operation history", () => {
  it("undoes and redoes a submitted changelist by restoring HEAD and pending state", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      const submitted = await repo.runSd(["submit", "-d", "edit a"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);

      const undo = await repo.runSd(["undo"]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      const undoEnvelope = parseEnvelope<{ command: string }>(undo.stdout);
      assert.equal(undoEnvelope.command, "undo");
      assert.equal(undoEnvelope.data.command, "submit");
      assert.equal(repo.readFile("a.txt"), "pending\n");
      const openedAfterUndo = parseEnvelope<{ changelists: Array<{ files: Array<{ path: string }> }> }>((await repo.runSd(["opened"])).stdout);
      assert.ok(openedAfterUndo.data.changelists.some((cl) => cl.files.some((file) => file.path === "a.txt")));

      const redo = await repo.runSd(["redo"]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      const redoEnvelope = parseEnvelope<{ command: string }>(redo.stdout);
      assert.equal(redoEnvelope.command, "redo");
      assert.equal(redoEnvelope.data.command, "submit");
      assert.equal(repo.readFile("a.txt"), "pending\n");
      const statusAfterRedo = parseEnvelope<{ summary: { clean: boolean; opened: number } }>((await repo.runSd(["status"])).stdout);
      assert.equal(statusAfterRedo.data.summary.clean, true);
      assert.equal(statusAfterRedo.data.summary.opened, 0);
    } finally {
      repo.destroy();
    }
  });

  it("undoes and redoes changelist metadata operations", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      const moved = await repo.runSd(["reopen", "-c", "feature", "a.txt"]);
      assert.equal(moved.status, 0, moved.stderr || moved.stdout);

      const undo = await repo.runSd(["undo"]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      let opened = parseEnvelope<{ changelists: Array<{ cl: string; files: Array<{ path: string }> }> }>((await repo.runSd(["opened"])).stdout);
      assert.ok(opened.data.changelists.some((cl) => cl.cl === "default" && cl.files.some((file) => file.path === "a.txt")));

      const redo = await repo.runSd(["redo"]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      opened = parseEnvelope<{ changelists: Array<{ cl: string; files: Array<{ path: string }> }> }>((await repo.runSd(["opened"])).stdout);
      assert.ok(opened.data.changelists.some((cl) => cl.cl === "feature" && cl.files.some((file) => file.path === "a.txt")));
    } finally {
      repo.destroy();
    }
  });

  it("undoes and redoes stream switches", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const switched = await repo.runSd(["stream", "feature"]);
      assert.equal(switched.status, 0, switched.stderr || switched.stdout);

      const undo = await repo.runSd(["undo"]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      let streams = parseEnvelope<{ name: string; current: boolean }[]>((await repo.runSd(["stream"])).stdout);
      assert.ok(streams.data.some((stream) => stream.name === "default" && stream.current));

      const redo = await repo.runSd(["redo"]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      streams = parseEnvelope<{ name: string; current: boolean }[]>((await repo.runSd(["stream"])).stdout);
      assert.ok(streams.data.some((stream) => stream.name === "feature" && stream.current));
    } finally {
      repo.destroy();
    }
  });

  it("undoes and redoes shelve operations", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });

      const shelved = await repo.runSd(["shelve"]);
      assert.equal(shelved.status, 0, shelved.stderr || shelved.stdout);

      const undo = await repo.runSd(["undo"]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      const undoEnvelope = parseEnvelope<{ command: string }>(undo.stdout);
      assert.equal(undoEnvelope.command, "undo");
      assert.equal(undoEnvelope.data.command, "shelve");
      const openedAfterUndo = parseEnvelope<{ changelists: Array<{ files: Array<{ path: string }> }> }>((await repo.runSd(["opened"])).stdout);
      assert.ok(openedAfterUndo.data.changelists.some((cl) => cl.files.some((file) => file.path === "a.txt")));

      const redo = await repo.runSd(["redo"]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      const redoEnvelope = parseEnvelope<{ command: string }>(redo.stdout);
      assert.equal(redoEnvelope.command, "redo");
      assert.equal(redoEnvelope.data.command, "shelve");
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

      const undo = await repo.runSd(["undo"]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);

      const readCommands = [
        { args: ["opened"], expectedStatus: 0 },
        { args: ["status"], expectedStatus: 0 },
        { args: ["schema"], expectedStatus: 0 },
        { args: ["doctor"], expectedStatus: 1 },
        { args: ["files", "a.txt"], expectedStatus: 0 },
        { args: ["print", "a.txt"], expectedStatus: 0 },
        { args: ["changes"], expectedStatus: 0 },
        { args: ["log"], expectedStatus: 0 },
      ] as const;

      for (const { args, expectedStatus } of readCommands) {
        const result = await repo.runSd([...args]);
        assert.equal(result.status, expectedStatus, `${args.join(" ")} failed: ${result.stderr || result.stdout}`);
      }

      const redo = await repo.runSd(["redo"]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      const redoEnvelope = parseEnvelope<{ command: string }>(redo.stdout);
      assert.equal(redoEnvelope.command, "redo");
      assert.equal(redoEnvelope.data.command, "submit");
    } finally {
      repo.destroy();
    }
  });

  it("refuses undo when newer workspace state is present", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"], ["b.txt", "base\n", "base b"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      const submitted = await repo.runSd(["submit", "-d", "edit a"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);

      repo.writeFile("b.txt", "newer\n");
      const undo = await repo.runSd(["undo"]);
      assert.equal(undo.status, 1);
      const envelope = parseEnvelope<unknown>(undo.stdout);
      assert.equal(envelope.ok, false);
      assert.match(undo.stdout, /workspace changed after submit/);
      assert.equal(repo.readFile("a.txt"), "pending\n");
      assert.equal(repo.readFile("b.txt"), "newer\n");
    } finally {
      repo.destroy();
    }
  });

  it("migrates legacy blackbox undo history into journal storage", () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const workspaceDir = repoWorkspaceDir(repo.cwd);
      const legacyHistoryPath = path.join(workspaceDir, "blackbox", "undo", "history.json");
      fs.mkdirSync(path.dirname(legacyHistoryPath), { recursive: true });
      fs.writeFileSync(
        legacyHistoryPath,
        JSON.stringify({
          version: 1,
          undo: [{
            eventId: "evt-1",
            command: "submit",
            argv: ["submit"],
            worktree: null,
            status: "ok",
            recordedAt: "2026-01-01T00:00:00.000Z",
            before: { file: "before", rel: "undo/snapshots/evt-before", stateHash: "abc" },
            after: { file: "after", rel: "undo/snapshots/evt-after", stateHash: "def" },
          }],
          redo: [],
        }, null, 2),
        "utf8",
      );

      const journalRoot = journalDir(workspaceDir);
      const history = readUndoHistory(workspaceDir);

      assert.equal(journalRoot, path.join(workspaceDir, "journal"));
      assert.ok(fs.existsSync(path.join(journalRoot, "undo", "history.json")));
      assert.ok(fs.existsSync(path.join(workspaceDir, "blackbox")));
      assert.equal(history.undo.length, 1);
      assert.equal(history.undo[0].command, "submit");
    } finally {
      repo.destroy();
    }
  });
});
