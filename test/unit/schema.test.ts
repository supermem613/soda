import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildSchema, type CommandSpec } from "../../src/registry.js";

const REQUIRED_PATHS: string[] = [
  "doctor",
  "schema",
  "update",
  // Opened-files surface.
  "opened",
  "revert",
  "assign",
  "diff",
  "submit",
  "pull",
  "push",
  "status",
  // Workspace / metadata surface.
  "sync",
  "change",
  "files",
  "print",
  "describe",
  "history",
  "journal",
  "filelog",
  "shelf",
  "label",
  "labels",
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

  it("advertises the opened nested changelists/files contract", () => {
    const schema = buildSchema("0.1.0") as {
      commands: Array<{ path: string[]; output?: { schema?: string } }>;
    };
    const opened = schema.commands.find((c) => c.path.join(" ") === "opened");
    assert.ok(opened, "opened command missing from schema");
    // opened nests files under their owning changelist (data.changelists[].files[])
    // with a sibling conflicts array, so its schema must describe that tree, not
    // the flat OpenedFile[] / discriminated-stream shapes.
    assert.match(opened!.output?.schema ?? "", /changelists/);
    assert.match(opened!.output?.schema ?? "", /files/);
    assert.match(opened!.output?.schema ?? "", /conflicts/);
  });

  it("does not advertise removed reopen command", () => {
    const schema = buildSchema("0.1.0") as { commands: Array<{ path: string[] }> };
    const seen = new Set(schema.commands.map((c) => c.path.join(" ")));
    assert.equal(seen.has("reopen"), false);
  });

  it("does not advertise the removed goto command", () => {
    const schema = buildSchema("0.1.0") as { commands: Array<{ path: string[] }> };
    const seen = new Set(schema.commands.map((c) => c.path.join(" ")));
    assert.equal(seen.has("goto"), false);
  });

  it("does not advertise the removed prompt command", () => {
    const schema = buildSchema("0.1.0") as { commands: Array<{ path: string[] }> };
    const seen = new Set(schema.commands.map((c) => c.path.join(" ")));
    assert.equal(seen.has("prompt"), false);
  });

  it("does not advertise removed branch or switch commands", () => {
    const schema = buildSchema("0.1.0") as { commands: Array<{ path: string[] }> };
    const seen = new Set(schema.commands.map((c) => c.path.join(" ")));
    assert.equal(seen.has("branch"), false);
    assert.equal(seen.has("switch"), false);
  });

  it("exposes sidequest help metadata for help parity", () => {
    const schema = buildSchema("0.1.0") as { commands: CommandSpec[] };
    const sidequest = schema.commands.find((command) => command.path.join(" ") === "sidequest");
    assert.ok(sidequest, "sidequest command missing from schema");
    const examples = Array.isArray(sidequest.examples) ? sidequest.examples : [];
    const pitfalls = Array.isArray(sidequest.pitfalls) ? sidequest.pitfalls : [];
    const criticalCases = Array.isArray(sidequest.criticalCases) ? sidequest.criticalCases : [];
    const seeAlso = Array.isArray(sidequest.seeAlso) ? sidequest.seeAlso : [];
    const exitCodes = Array.isArray(sidequest.exitCodes) ? sidequest.exitCodes : [];
    assert.ok(examples.length > 0, "sidequest schema should expose examples");
    assert.ok(pitfalls.length > 0, "sidequest schema should expose pitfalls");
    assert.ok(criticalCases.length > 0, "sidequest schema should expose critical cases");
    assert.ok(seeAlso.length > 0, "sidequest schema should expose see-also links");
    assert.ok(exitCodes.length > 0, "sidequest schema should expose exit-code metadata");
  });

  it("documents the sidequest start sparse-worktree flag", () => {
    const schema = buildSchema("0.1.0") as { commands: Array<{ path: string[]; input?: { flags?: Array<{ name: string }> } }> };
    const sidequest = schema.commands.find((c) => c.path.join(" ") === "sidequest");
    assert.ok(sidequest, "sidequest command missing from schema");
    const flagNames = new Set(sidequest!.input?.flags?.map((flag) => flag.name));
    assert.ok(flagNames?.has("--sparse"), "sidequest schema omits --sparse");
  });
});
