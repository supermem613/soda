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
  return /* SAFETY: asserted as Envelope<T>. */ JSON.parse(stdout) as Envelope<T>;
}

function parseOpened(stdout: string): { changelists: Array<{ cl: string; files: Array<{ path: string }> }> } {
  return parseEnvelope<{ changelists: Array<{ cl: string; files: Array<{ path: string }> }> }>(stdout).data;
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

describe("undo/redo local commands", () => {
  it("undoes and redoes change creation", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const created = await repo.runSd(["change", "local"]);
      assert.equal(created.status, 0, created.stderr || created.stdout);
      const createdEnvelope = parseEnvelope<Array<{ cl?: string; action?: string }>>(created.stdout);
      assert.ok(createdEnvelope.data.some((record) => record.cl === "local" && record.action === "created"));

      const undoEventId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoEventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      const undoEnvelope = parseEnvelope<{ command: string; eventId: string }>(undo.stdout);
      assert.equal(undoEnvelope.data.command, "change");
      assert.equal(undoEnvelope.data.eventId, undoEventId);
      const openedAfterUndo = parseOpened((await repo.runSd(["opened"])).stdout);
      assert.ok(!openedAfterUndo.changelists.some((cl) => cl.cl === "local"));

      const redoEventId = latestRedoEventId(repo);
      const redo = await repo.runSd(["redo", redoEventId]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      const redoEnvelope = parseEnvelope<{ command: string; eventId: string }>(redo.stdout);
      assert.equal(redoEnvelope.data.command, "change");
      assert.equal(redoEnvelope.data.eventId, redoEventId);
    } finally {
      repo.destroy();
    }
  });

});
