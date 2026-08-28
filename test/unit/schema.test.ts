import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildSchema, type CommandSpec, validateCommandSpecs } from "../../src/registry.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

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
    const schema = /* SAFETY: asserted as { commands: Array<{ path: string[] }> }. */ buildSchema("0.1.0") as { commands: Array<{ path: string[] }> };
    const seen = new Set(schema.commands.map((c) => c.path.join(" ")));
    for (const p of REQUIRED_PATHS) {
      assert.ok(seen.has(p), `missing command in schema: ${p}`);
    }
  });

  it("supports prefix filtering and summary output", () => {
    const schema = /* SAFETY: asserted as { commandCount: number; commandPaths: string[][] }. */ buildSchema("0.1.0", ["doctor"], true) as { commandCount: number; commandPaths: string[][] };
    assert.equal(schema.commandCount, 1);
    assert.deepEqual(schema.commandPaths, [["doctor"]]);
  });

  it("returns full metadata for a selected command path", () => {
    const schema = /* SAFETY: asserted as { commands: Array<{ path: string[]; description?: string; labeledExamples?: unknown[]; exitCodes?: unknown[]; seeAlso?: unknown[]; }>; }. */ buildSchema("0.1.0", ["doctor"]) as {
      commands: Array<{
        path: string[];
        description?: string;
        labeledExamples?: unknown[];
        exitCodes?: unknown[];
        seeAlso?: unknown[];
      }>;
    };
    assert.deepEqual(schema.commands.map((command) => command.path.join(" ")), ["doctor"]);
    const doctor = schema.commands[0];
    assert.ok(isRuntimeString(doctor.description) && doctor.description.trim().length > 0, "selected command should include description");
    assert.ok(Array.isArray(doctor.labeledExamples) && doctor.labeledExamples.length > 0, "selected command should include labeled examples");
    assert.ok(Array.isArray(doctor.exitCodes) && doctor.exitCodes.length > 0, "selected command should include exit codes");
    assert.ok(Array.isArray(doctor.seeAlso) && doctor.seeAlso.length > 0, "selected command should include see-also references");
  });

  it("validates command-spec examples, exit codes, and see-also targets", () => {
    const failures = validateCommandSpecs();
    assert.deepEqual(failures, [], `invalid command specs: ${failures.join("; ")}`);
  });

  it("advertises a truthful JSON-only contract", () => {
    const schema = /* SAFETY: asserted as { envelope: { stdout: string }; globalFlags: Array<{ name: string; summary: string }>; }. */ buildSchema("0.1.0") as {
      envelope: { stdout: string };
      globalFlags: Array<{ name: string; summary: string }>;
    };
    // soda is JSON-only: the envelope says JSON is the only output and there is
    // no human/text format flag.
    assert.match(schema.envelope.stdout, /JSON/);
    assert.match(schema.envelope.stdout, /only `sd help` and explicit `-h` screens are plain text/i);
    assert.match(schema.envelope.stdout, /Invalid non-help usage returns a JSON error envelope/);
    assert.match(schema.envelope.stdout, /missingParameter/);
    assert.match(schema.envelope.stdout, /schema/);
    assert.match(schema.envelope.stdout, /help/);
    assert.match(schema.envelope.stdout, /-V flag is the text exception/);

    const flagNames = new Set(schema.globalFlags.map((f) => f.name));
    for (const flag of ["--text", "-ztag", "--json", "-Mj", "-G"]) {
      assert.equal(flagNames.has(flag), false, `there is no ${flag} output-format flag`);
    }
  });

  it("advertises the opened nested changelists/files contract", () => {
    const schema = /* SAFETY: asserted as { commands: Array<{ path: string[]; output?: { schema?: string } }>; }. */ buildSchema("0.1.0") as {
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

  it("advertises an optional clone target path", () => {
    const schema = /* SAFETY: asserted as { commands: Array<{ path: string[]; input?: { positionals?: Array<{ name?: string; required?: boolean }> }; examples?: string[]; labeledExamples?: Array<{ command?: string }>; }>; }. */ buildSchema("0.1.0") as {
      commands: Array<{
        path: string[];
        input?: { positionals?: Array<{ name?: string; required?: boolean }> };
        examples?: string[];
        labeledExamples?: Array<{ command?: string }>;
      }>;
    };
    const clone = schema.commands.find((c) => c.path.join(" ") === "clone");
    assert.ok(clone, "clone command missing from schema");

    const positionals = Array.isArray(clone.input?.positionals) ? clone.input!.positionals! : [];
    const remote = positionals.find((p) => p.name === "remote");
    const path = positionals.find((p) => p.name === "path");
    assert.ok(remote, "clone schema should expose a remote positional");
    assert.equal(remote!.required, true, "clone schema should require a remote");
    assert.ok(path, "clone schema should expose a path positional");
    assert.equal(path!.required, false, "clone schema should make path optional");

    const examples = [
      ...(Array.isArray(clone.examples) ? clone.examples : []),
      ...(Array.isArray(clone.labeledExamples)
        ? clone.labeledExamples.map((example) => example.command).filter((command): command is string => isRuntimeString(command))
        : []),
    ];
    const hasOmittedPathExample = examples.some((command) => {
      const normalized = command.trim();
      return normalized.startsWith("clone ") && !/clone\s+\S+\s+\S+/.test(normalized);
    });
    assert.ok(hasOmittedPathExample, "clone schema should include an example that invokes clone without an explicit path");
  });

  it("does not advertise removed reopen command", () => {
    const schema = /* SAFETY: asserted as { commands: Array<{ path: string[] }> }. */ buildSchema("0.1.0") as { commands: Array<{ path: string[] }> };
    const seen = new Set(schema.commands.map((c) => c.path.join(" ")));
    assert.equal(seen.has("reopen"), false);
  });

  it("does not advertise the removed goto command", () => {
    const schema = /* SAFETY: asserted as { commands: Array<{ path: string[] }> }. */ buildSchema("0.1.0") as { commands: Array<{ path: string[] }> };
    const seen = new Set(schema.commands.map((c) => c.path.join(" ")));
    assert.equal(seen.has("goto"), false);
  });

  it("does not advertise the removed prompt command", () => {
    const schema = /* SAFETY: asserted as { commands: Array<{ path: string[] }> }. */ buildSchema("0.1.0") as { commands: Array<{ path: string[] }> };
    const seen = new Set(schema.commands.map((c) => c.path.join(" ")));
    assert.equal(seen.has("prompt"), false);
  });

  it("does not advertise removed branch or switch commands", () => {
    const schema = /* SAFETY: asserted as { commands: Array<{ path: string[] }> }. */ buildSchema("0.1.0") as { commands: Array<{ path: string[] }> };
    const seen = new Set(schema.commands.map((c) => c.path.join(" ")));
    assert.equal(seen.has("branch"), false);
    assert.equal(seen.has("switch"), false);
  });

  it("requires help metadata for every generated command entry", () => {
    const schema = /* SAFETY: asserted as { commands: CommandSpec[] }. */ buildSchema("0.1.0") as { commands: CommandSpec[] };
    const failures: string[] = [];
    for (const spec of schema.commands) {
      const path = spec.path.join(" ");
      const metadata = /* SAFETY: asserted as CommandSpec & { description?: unknown; labeledExamples?: unknown; exitCodes?: unknown; seeAlso?: unknown; }. */ spec as CommandSpec & {
        description?: unknown;
        labeledExamples?: unknown;
        exitCodes?: unknown;
        seeAlso?: unknown;
      };
      if (!isRuntimeString(metadata.description) || metadata.description.trim().length === 0) {
        failures.push(`${path}: missing description`);
      }
      if (!Array.isArray(metadata.labeledExamples) || metadata.labeledExamples.length === 0) {
        failures.push(`${path}: missing labeledExamples`);
      }
      if (!Array.isArray(metadata.exitCodes) || metadata.exitCodes.length === 0) {
        failures.push(`${path}: missing exitCodes`);
      }
      if (!Array.isArray(metadata.seeAlso) || metadata.seeAlso.length === 0) {
        failures.push(`${path}: missing seeAlso`);
      }
    }
    assert.deepEqual(failures, [], `commands missing help metadata: ${failures.join("; ")}`);
  });

  it("resolves every see-also target to a real registry command path", () => {
    const schema = /* SAFETY: asserted as { commands: Array<{ path: string[]; seeAlso?: Array<{ command?: string }> }> }. */ buildSchema("0.1.0") as { commands: Array<{ path: string[]; seeAlso?: Array<{ command?: string }> }> };
    const commandPaths = new Set(schema.commands.map((command) => command.path.join(" ")));
    const failures: string[] = [];
    for (const spec of schema.commands) {
      const path = spec.path.join(" ");
      for (const reference of Array.isArray((/* SAFETY: asserted as { seeAlso?: unknown }. */ spec as { seeAlso?: unknown }).seeAlso) ? (/* SAFETY: asserted as Array<{ command?: string }> | []. */ (/* SAFETY: asserted as { seeAlso?: unknown }. */ spec as { seeAlso?: unknown }).seeAlso as Array<{ command?: string }> | []) : []) {
        const target = reference.command?.trim();
        if (!target) {
          failures.push(`${path}: missing seeAlso target`);
          continue;
        }
        const normalized = target.replace(/^sd\s+/i, "").replace(/^help\s+/i, "").trim();
        if (!commandPaths.has(normalized)) {
          failures.push(`${path}: unresolved seeAlso target ${target}`);
        }
      }
    }
    assert.deepEqual(failures, [], `broken seeAlso references: ${failures.join("; ")}`);
  });

  it("exposes sidequest help metadata for help parity", () => {
    const schema = /* SAFETY: asserted as { commands: CommandSpec[] }. */ buildSchema("0.1.0") as { commands: CommandSpec[] };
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
    const schema = /* SAFETY: asserted as { commands: Array<{ path: string[]; input?: { flags?: Array<{ name: string }> } }> }. */ buildSchema("0.1.0") as { commands: Array<{ path: string[]; input?: { flags?: Array<{ name: string }> } }> };
    const sidequest = schema.commands.find((c) => c.path.join(" ") === "sidequest");
    assert.ok(sidequest, "sidequest command missing from schema");
    const flagNames = new Set(sidequest!.input?.flags?.map((flag) => flag.name));
    assert.ok(flagNames?.has("-z"), "sidequest schema omits -z");
  });
});
