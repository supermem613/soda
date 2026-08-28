import { strict as assert } from "node:assert";
import os from "node:os";
import path from "node:path";
import { existsSync, rmSync } from "node:fs";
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

describe("undo/redo read-only command matrix", () => {
  it("read-only commands preserve redo history", async () => {
    const vdiffHtmlPath = path.join(os.tmpdir(), `sd-vdiff-preview-${process.pid}-${Math.random().toString(36).slice(2)}.html`);
    const cases: Array<{ name: string; args: string[]; expectedStatus?: number }> = [
      { name: "opened", args: ["opened"] },
      { name: "status", args: ["status"] },
      { name: "files", args: ["files", "a.txt"] },
      { name: "print", args: ["print", "a.txt"] },
      { name: "history", args: ["history"] },
      { name: "doctor", args: ["doctor"] },
      { name: "schema", args: ["schema"] },
      { name: "chunks", args: ["chunks", "a.txt"] },
      { name: "conflicts", args: ["conflicts"] },
      { name: "diff", args: ["diff", "a.txt"] },
      { name: "tdiff", args: ["tdiff"] },
      { name: "review", args: ["review", "list"] },
      { name: "vdiff", args: ["vdiff", "-o", vdiffHtmlPath] },
      { name: "journal", args: ["journal"] },
      { name: "materialize", args: ["materialize", "a.txt"] },
      { name: "describe", args: ["describe", "HEAD"] },
      { name: "annotate", args: ["annotate", "a.txt"] },
      { name: "filelog", args: ["filelog", "a.txt"] },
      { name: "labels", args: ["labels"] },
      { name: "shelve list", args: ["shelf", "list"] },
      { name: "shelve show", args: ["shelf", "show", "default"] },
    ];

    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      await repo.open("edit", ["a.txt"], { content: "pending\n" });
      const shelved = await repo.runSd(["shelf", "save", "default"]);
      assert.equal(shelved.status, 0, shelved.stderr || shelved.stdout);
      const shelfIdDefault = (/* SAFETY: asserted as { data: Array<{ id: string }> }. */ JSON.parse(shelved.stdout) as { data: Array<{ id: string }> }).data[0].id;
      const showCase = cases.find((c) => c.name === "shelve show");
      if (showCase) {
        showCase.args = ["shelf", "show", shelfIdDefault];
      }
      const restored = await repo.runSd(["shelf", "restore", shelfIdDefault, "-k"]);
      assert.equal(restored.status, 0, restored.stderr || restored.stdout);
      const submitted = await repo.runSd(["submit", "-d", "edit read-preserves-redo"]);
      assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);

      const undoEventId = latestUndoEventId(repo);
      const undo = await repo.runSd(["undo", undoEventId]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      const undoEnvelope = parseEnvelope<{ command: string; eventId: string; dryRun?: boolean }>(undo.stdout);
      assert.equal(undoEnvelope.command, "undo");
      assert.equal(undoEnvelope.data.command, "submit");
      assert.equal(undoEnvelope.data.eventId, undoEventId);
      assert.equal(undoEnvelope.data.dryRun, false);

      for (const { name, args, expectedStatus = 0 } of cases) {
        const readResult = await repo.runSd([...args]);
        assert.equal(readResult.status, expectedStatus, `${name} failed: ${readResult.stderr || readResult.stdout}`);
      }

      assert.ok(existsSync(vdiffHtmlPath), "vdiff should write its html artifact outside the workspace");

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
      assert.equal(statusAfterRedo.data.summary.clean, true, "expected clean status after redo");
      assert.equal(statusAfterRedo.data.summary.opened, 0, "expected no opened files after redo");
    } finally {
      rmSync(vdiffHtmlPath, { force: true });
      repo.destroy();
    }
  });
});
