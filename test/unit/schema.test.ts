import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildSchema } from "../../src/registry.js";

const REQUIRED_PATHS: string[] = [
  "doctor",
  "schema",
  "update",
  // MVP
  "info",
  "where",
  "edit",
  "add",
  "delete",
  "opened",
  "revert",
  "diff",
  "submit",
  // v1
  "sync",
  "change",
  "status",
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
  "help",
  // stub-refuse
  "integrate",
  "resolve",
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
