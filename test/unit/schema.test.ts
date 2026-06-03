import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildSchema } from "../../src/registry.js";

const REQUIRED_PATHS: string[] = [
  "doctor",
  "schema",
  "update",
  // Opened-files surface.
  "info",
  "where",
  "edit",
  "add",
  "delete",
  "opened",
  "revert",
  "reopen",
  "diff",
  "submit",
  // Workspace / metadata surface.
  "sync",
  "change",
  "fstat",
  "files",
  "have",
  "print",
  "describe",
  "changes",
  "pending",
  "filelog",
  "shelve",
  "unshelve",
  "label",
  "labels",
  "help",
];

describe("schema", () => {
  it("lists all required commands", () => {
    const schema = buildSchema("0.1.0") as { commands: Array<{ path: string[] }> };
    const seen = new Set(schema.commands.map((c) => c.path.join(" ")));
    for (const p of REQUIRED_PATHS) {
      assert.ok(seen.has(p), `missing command in schema: ${p}`);
    }
  });

  it("supports prefix filtering and summary output", () => {
    const schema = buildSchema("0.1.0", ["doctor"], true) as { commandCount: number; commandPaths: string[][] };
    assert.equal(schema.commandCount, 1);
    assert.deepEqual(schema.commandPaths, [["doctor"]]);
  });
});
