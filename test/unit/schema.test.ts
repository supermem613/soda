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

  it("advertises a truthful JSON-only contract", () => {
    const schema = buildSchema("0.1.0") as {
      envelope: { stdout: string };
      globalFlags: Array<{ name: string; summary: string }>;
    };
    // soda is JSON-only: the envelope says JSON is the only output and there is
    // no human/text format flag.
    assert.match(schema.envelope.stdout, /JSON/);
    assert.match(schema.envelope.stdout, /JSON-only|no human|only `--help`/i);

    const flagNames = new Set(schema.globalFlags.map((f) => f.name));
    for (const flag of ["--text", "-ztag", "--json", "-Mj", "-G"]) {
      assert.equal(flagNames.has(flag), false, `there is no ${flag} output-format flag`);
    }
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

  it("does not advertise the removed prompt command", () => {
    const schema = buildSchema("0.1.0") as { commands: Array<{ path: string[] }> };
    const seen = new Set(schema.commands.map((c) => c.path.join(" ")));
    assert.equal(seen.has("prompt"), false);
  });
});
