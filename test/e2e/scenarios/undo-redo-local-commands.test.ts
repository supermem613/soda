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

function parseOpened(stdout: string): { changelists: Array<{ cl: string; files: Array<{ path: string }> }> } {
  return parseEnvelope<{ changelists: Array<{ cl: string; files: Array<{ path: string }> }> }>(stdout).data;
}

describe("undo/redo local commands", () => {
  it("undoes and redoes change creation", async () => {
    const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const created = await repo.runSd(["change", "local"]);
      assert.equal(created.status, 0, created.stderr || created.stdout);

      const openedAfterCreate = parseOpened((await repo.runSd(["opened"])).stdout);
      assert.ok(openedAfterCreate.changelists.some((cl) => cl.cl === "local"));

      const undo = await repo.runSd(["undo"]);
      assert.equal(undo.status, 0, undo.stderr || undo.stdout);
      const openedAfterUndo = parseOpened((await repo.runSd(["opened"])).stdout);
      assert.ok(!openedAfterUndo.changelists.some((cl) => cl.cl === "local"));

      const redo = await repo.runSd(["redo"]);
      assert.equal(redo.status, 0, redo.stderr || redo.stdout);
      const openedAfterRedo = parseOpened((await repo.runSd(["opened"])).stdout);
      assert.ok(openedAfterRedo.changelists.some((cl) => cl.cl === "local"));
    } finally {
      repo.destroy();
    }
  });

});
