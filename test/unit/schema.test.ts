import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildSchema } from "../../src/registry.js";

const REQUIRED_PATHS: string[] = [
  "doctor",
  "schema",
  "update",
  // Opened-files surface.
  "opened",
  "revert",
  "reopen",
  "diff",
  "submit",
  "pull",
  "push",
  "status",
  "branch",
  "switch",
  // Workspace / metadata surface.
  "sync",
  "change",
  "files",
  "print",
  "describe",
  "changes",
  "filelog",
  "shelve",
  "unshelve",
  "label",
  "labels",
  "undo",
  "pack",
  "apply",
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

  it("advertises a truthful JSON-by-default contract", () => {
    const schema = buildSchema("0.1.0") as {
      envelope: { stdout: string };
      globalFlags: Array<{ name: string; summary: string }>;
    };
    // After the JSON-default flip the envelope must say JSON is the default and
    // that --text/-ztag are the opt-out, not claim JSON requires --json.
    assert.match(schema.envelope.stdout, /JSON by default/i);
    assert.match(schema.envelope.stdout, /--text/);

    // The format globals an agent needs must be discoverable from the schema.
    const flagNames = new Set(schema.globalFlags.map((f) => f.name));
    for (const flag of ["--json", "--text", "-ztag"]) {
      assert.ok(flagNames.has(flag), `schema globalFlags must advertise ${flag}`);
    }
    const json = schema.globalFlags.find((f) => f.name === "--json");
    assert.match(json!.summary, /default/i, "--json summary must state it is the default");
  });

  it("advertises the opened per-CL discriminated-union contract", () => {
    const schema = buildSchema("0.1.0") as {
      commands: Array<{ path: string[]; output?: { schema?: string } }>;
    };
    const opened = schema.commands.find((c) => c.path.join(" ") === "opened");
    assert.ok(opened, "opened command missing from schema");
    // opened emits a kind-discriminated stream (changelist + file records),
    // so its schema must NOT claim the flat OpenedFile[] shape that
    // edit/add/delete/reopen produce.
    assert.equal(opened!.output?.schema, "OpenedRecord[]");
  });
});
