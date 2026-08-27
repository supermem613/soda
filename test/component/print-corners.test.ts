import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";

type JsonRecord = JsonObject;

function parseJson(stdout: string): { ok: boolean; command: string; data?: JsonRecord[] } {
  return /* SAFETY: asserted as { ok: boolean; command: string; data?: JsonRecord[] }. */ JSON.parse(stdout) as { ok: boolean; command: string; data?: JsonRecord[] };
}

function data(stdout: string): JsonRecord[] {
  const json = parseJson(stdout);
  assert.equal(json.ok, true);
  assert.equal(json.command, "print");
  assert.ok(Array.isArray(json.data));
  return /* SAFETY: asserted as JsonRecord[]. */ json.data as JsonRecord[];
}

describe("print / current contents and history", () => {
  it("prints the current contents of a tracked file", async () => {
    const r = new TestRepo({ seed: [["notes.txt", "draft\n", "seed notes"]] });
    try {
      const out = await r.runSd(["print", "notes.txt"]);
      assert.equal(out.status, 0, out.stderr);
      const record = data(out.stdout)[0];
      assert.equal(String(record.path), "notes.txt");
      assert.equal(String(record.content), "draft\n");
    } finally {
      r.destroy();
    }
  });

  it("prints a file from an earlier revision with a revspec", async () => {
    const r = new TestRepo({ seed: [["notes.txt", "draft\n", "seed notes"]] });
    try {
      r.writeFile("notes.txt", "updated\n");
      r.runGit(["add", "notes.txt"]);
      r.runGit(["commit", "-qm", "update notes"]);

      const out = await r.runSd(["print", "notes.txt@HEAD~1"]);
      assert.equal(out.status, 0, out.stderr);
      const record = data(out.stdout)[0];
      assert.equal(String(record.path), "notes.txt");
      assert.equal(String(record.content), "draft\n");
    } finally {
      r.destroy();
    }
  });
});
