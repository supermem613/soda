import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { TestRepo } from "../harness.js";

interface Envelope<T> {
  ok: boolean;
  command: string;
  data: T;
}

function parseEnvelope<T>(stdout: string): Envelope<T> {
  return JSON.parse(stdout) as Envelope<T>;
}

describe("undo/redo read-only command matrix", () => {
  it("read-only commands preserve redo history", async () => {
    const cases: Array<{ name: string; args: string[]; expectedStatus?: number }> = [
      { name: "opened", args: ["opened"] },
      { name: "status", args: ["status"] },
      { name: "files", args: ["files", "a.txt"] },
      { name: "print", args: ["print", "a.txt"] },
      { name: "changes", args: ["changes"] },
      { name: "log", args: ["log"] },
      { name: "doctor", args: ["doctor"], expectedStatus: 1 },
      { name: "schema", args: ["schema"] },
      { name: "chunks", args: ["chunks", "a.txt"] },
      { name: "conflicts", args: ["conflicts"] },
      { name: "diff", args: ["diff", "a.txt"] },
      { name: "blackbox", args: ["blackbox", "latest"] },
      { name: "materialize", args: ["materialize", "a.txt"] },
      { name: "describe", args: ["describe", "HEAD"] },
      { name: "filelog", args: ["filelog", "a.txt"] },
      { name: "labels", args: ["labels"] },
    ];

    for (const { name, args, expectedStatus = 0 } of cases) {
      const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
      try {
        await repo.open("edit", ["a.txt"], { content: "pending\n" });
        const submitted = await repo.runSd(["submit", "-d", `edit ${name}`]);
        assert.equal(submitted.status, 0, submitted.stderr || submitted.stdout);

        const undo = await repo.runSd(["undo"]);
        assert.equal(undo.status, 0, undo.stderr || undo.stdout);
        const undoEnvelope = parseEnvelope<{ command: string }>(undo.stdout);
        assert.equal(undoEnvelope.command, "undo");
        assert.equal(undoEnvelope.data.command, "submit");

        const readResult = await repo.runSd([...args]);
        assert.equal(readResult.status, expectedStatus, `${name} failed: ${readResult.stderr || readResult.stdout}`);

        const redo = await repo.runSd(["redo"]);
        assert.equal(redo.status, 0, redo.stderr || redo.stdout);
        const redoEnvelope = parseEnvelope<{ command: string }>(redo.stdout);
        assert.equal(redoEnvelope.command, "redo");
        assert.equal(redoEnvelope.data.command, "submit");
        assert.equal(repo.readFile("a.txt"), "pending\n");

        const statusAfterRedo = parseEnvelope<{ summary: { clean: boolean; opened: number } }>((await repo.runSd(["status"])).stdout);
        assert.equal(statusAfterRedo.data.summary.clean, true, `${name}: expected clean status after redo`);
        assert.equal(statusAfterRedo.data.summary.opened, 0, `${name}: expected no opened files after redo`);
      } finally {
        repo.destroy();
      }
    }
  });
});
