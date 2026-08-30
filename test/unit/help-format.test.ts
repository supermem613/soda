import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

import { buildProgram } from "../../src/cli-main.js";
import { renderCommandHelp } from "../../src/cli/help-format.js";
import { buildSchema, type CommandSpec } from "../../src/registry.js";

const ESC = String.fromCharCode(27);

interface StreamRecord {
  columns?: number;
  isTTY?: boolean;
}

function withStreamRecord<T>(stream: NodeJS.WriteStream, streamInfo: StreamRecord, run: () => T): T {
  const columnsDescriptor = Object.getOwnPropertyDescriptor(stream, "columns");
  const isTtyDescriptor = Object.getOwnPropertyDescriptor(stream, "isTTY");
  Object.defineProperty(stream, "columns", { configurable: true, value: streamInfo.columns });
  Object.defineProperty(stream, "isTTY", { configurable: true, value: streamInfo.isTTY });
  try {
    return run();
  } finally {
    if (columnsDescriptor) {
      Object.defineProperty(stream, "columns", columnsDescriptor);
    } else {
      Reflect.deleteProperty(stream, "columns");
    }
    if (isTtyDescriptor) {
      Object.defineProperty(stream, "isTTY", isTtyDescriptor);
    } else {
      Reflect.deleteProperty(stream, "isTTY");
    }
  }
}

function withOutputForms<T>(streams: { stdout?: StreamRecord; stderr?: StreamRecord }, run: () => T): T {
  return withStreamRecord(process.stdout, streams.stdout ?? {}, () =>
    withStreamRecord(process.stderr, streams.stderr ?? {}, run));
}

describe("top-level help formatting", () => {
  it("keeps non-tty help detailed and grouped", () => {
    const help = withOutputForms({ stderr: { columns: undefined, isTTY: false } }, () => buildProgram({}).helpInformation());

    assert.match(help, / {2}== Workspace ==\n {2}- chunks \[options\] \[file\]\n {4}List the per-chunk ownership/);
    assert.match(help, / {2}== Changelists ==\n {2}- abort \[options\]\n {4}Abort the active conflict transaction/);
    assert.match(help, / {2}- change \[options\] \[cl\]\n {4}Create, delete, or protect\/unprotect/);
    assert.ok(help.indexOf("  == Workspace ==") < help.indexOf("  == Changelists =="));
    assert.equal(help.includes(`${ESC}[`), false);
  });

  it("flows wrapped command cards horizontally when the terminal is wide", () => {
    const help = withOutputForms({ stderr: { columns: 160, isTTY: false } }, () => buildProgram({}).helpInformation());

    assert.match(help, / {2}- chunks \[options\] \[file\]\s+\|\s+- conflicts \[options\]/);
    assert.match(help, / {4}List the per-chunk ownership.+List carried conflicts/);
    assert.match(help, /freshness tokens/);
  });

  it("styles section names and command names when stderr is interactive", () => {
    const help = withOutputForms({
      stdout: { columns: 160, isTTY: false },
      stderr: { columns: 160, isTTY: true },
    }, () => buildProgram({}).helpInformation());

    assert.ok(help.includes(`${ESC}[1m${ESC}[36m== Workspace ==${ESC}[0m`));
    assert.ok(help.includes(`${ESC}[1m${ESC}[33m- chunks [options] [file]`));
    assert.ok(help.includes(`- chunks [options] [file]${ESC}[0m  `));
    assert.equal(help.includes(`${ESC}[33m    List the per-chunk ownership`), false);
  });
});

describe("registry-generated rich help", () => {
  it("renders clone positional usage and arguments", () => {
    const help = renderCommandHelp("clone", { isTTY: false });

    assert.match(help, /sd clone <remote> \[path\]/);
    assert.match(help, /Arguments[\s\S]*\bremote\b[\s\S]*\bpath\b/);
  });

  it("renders chunk required positional usage and arguments", () => {
    const help = renderCommandHelp("chunk", { isTTY: false });

    assert.match(help, /sd chunk <spec>/);
    assert.match(help, /Arguments[\s\S]*- spec:/);
  });

  it("renders opened string flag value placeholders", () => {
    const help = renderCommandHelp("opened", { isTTY: false });

    assert.match(help, /-c <cl>/);
  });

  it("lists stream subcommands and compact flags", () => {
    const help = renderCommandHelp("stream", { isTTY: false });

    assert.match(help, /Subcommands/);
    assert.match(help, /create <name>/);
    assert.match(help, /switch <name>/);
    assert.match(help, /delete <name>/);
    assert.match(help, /compact/);
    assert.match(help, /-d <text>/);
    assert.match(help, /-b <rev>/);
  });

  it("lists shelf restore flags on parent help", () => {
    const help = renderCommandHelp("shelf", { isTTY: false });

    assert.match(help, /Subcommands/);
    assert.match(help, /restore \[id\]/);
    assert.match(help, /-c <cl>/);
  });

  it("lists dev git-interlock disable flags on parent help", () => {
    const help = renderCommandHelp("dev", { isTTY: false });

    assert.match(help, /Subcommands/);
    assert.match(help, /git-interlock disable/);
    assert.match(help, /-d <reason>/);
  });

  it("lists label delete as a subcommand with optional name", () => {
    const help = renderCommandHelp("label", { isTTY: false });

    assert.match(help, /sd label \[name\]/);
    assert.match(help, /Subcommands/);
    assert.match(help, /delete <name>/);
  });

  it("renders the vdiff target grammar and disambiguation rules", () => {
    const help = renderCommandHelp("vdiff", { isTTY: false });

    assert.match(help, /sd vdiff \[target\]/);
    assert.match(help, /Use \. for the current stream/);
    assert.match(help, /bare targets try stream first, then commit-ish or pending changelist/);
    assert.match(help, /cannot be combined with -s, -c, -i, or -p/);
    assert.match(help, /commit-history pane is opened by the \.\.\. alias/);
    assert.match(help, /\.\.\. shows the working tree with the commit-history pane/);
    assert.match(help, /Use -c to force commit-ish or pending-changelist interpretation/);
  });

  it("renders sidequest and status help sections from registry metadata", () => {
    const schema = /* SAFETY: asserted as { commands: CommandSpec[] }. */ buildSchema("0.1.0") as { commands: CommandSpec[] };
    const sidequest = schema.commands.find((command) => command.path.join(" ") === "sidequest");
    const status = schema.commands.find((command) => command.path.join(" ") === "status");
    assert.ok(sidequest, "sidequest command missing from schema");
    assert.ok(status, "status command missing from schema");

    const sidequestExamples = Array.isArray(sidequest.examples) ? sidequest.examples : [];
    const sidequestPitfalls = Array.isArray(sidequest.pitfalls) ? sidequest.pitfalls : [];
    const sidequestCriticalCases = Array.isArray(sidequest.criticalCases) ? sidequest.criticalCases : [];
    const sidequestSeeAlso = Array.isArray(sidequest.seeAlso) ? sidequest.seeAlso : [];
    const sidequestExitCodes = Array.isArray(sidequest.exitCodes) ? sidequest.exitCodes : [];
    assert.ok(sidequestExamples.length > 0, "sidequest schema should expose examples");
    assert.ok(sidequestPitfalls.length > 0, "sidequest schema should expose pitfalls");
    assert.ok(sidequestCriticalCases.length > 0, "sidequest schema should expose critical cases");
    assert.ok(sidequestSeeAlso.length > 0, "sidequest schema should expose see-also links");
    assert.ok(sidequestExitCodes.length > 0, "sidequest schema should expose exit-code metadata");

    const statusExamples = Array.isArray(status.examples) ? status.examples : [];
    const statusSeeAlso = Array.isArray(status.seeAlso) ? status.seeAlso : [];
    assert.ok(statusExamples.length > 0, "status schema should expose examples");
    assert.ok(statusSeeAlso.length > 0, "status schema should expose see-also links");

    const sidequestHelp = renderCommandHelp("sidequest", { isTTY: false });
    assert.match(sidequestHelp, /Description/);
    assert.match(sidequestHelp, /Arguments/);
    assert.match(sidequestHelp, /Flags/);
    assert.match(sidequestHelp, /-z <paths\.\.\.>/);
    assert.match(sidequestHelp, /Exit codes/);
    assert.match(sidequestHelp, /Examples/);
    assert.match(sidequestHelp, /Critical cases/);
    assert.match(sidequestHelp, /Pitfalls/);
    assert.match(sidequestHelp, /See also/);
    for (const example of sidequestExamples.slice(0, 3)) {
      assert.ok(sidequestHelp.includes(example), `sidequest help should render example ${example}`);
    }
    for (const pitfall of sidequestPitfalls.slice(0, 1)) {
      assert.ok(sidequestHelp.includes(pitfall), `sidequest help should render pitfall ${pitfall}`);
    }
    for (const criticalCase of sidequestCriticalCases.slice(0, 1)) {
      assert.ok(sidequestHelp.includes(criticalCase), `sidequest help should render critical case ${criticalCase}`);
    }
    for (const link of sidequestSeeAlso.slice(0, 2)) {
      const label = isRuntimeString(link) ? link : (link.label ?? link.command ?? "");
      assert.ok(label, "sidequest help should have a see-also label");
      assert.ok(sidequestHelp.includes(label), `sidequest help should render see-also link ${label}`);
    }
    for (const exitCode of sidequestExitCodes.slice(0, 1)) {
      const token = isRuntimeString(exitCode) ? exitCode : (exitCode.summary ?? `${exitCode.code ?? ""}`);
      assert.ok(token, "sidequest help should have exit-code metadata");
      assert.ok(sidequestHelp.includes(token), `sidequest help should render exit code metadata ${token}`);
    }

    const statusHelp = renderCommandHelp("status", { isTTY: false });
    assert.match(statusHelp, /Examples/);
    assert.match(statusHelp, /See also/);
    for (const example of statusExamples.slice(0, 2)) {
      assert.ok(statusHelp.includes(example), `status help should render example ${example}`);
    }
    for (const link of statusSeeAlso.slice(0, 2)) {
      const label = isRuntimeString(link) ? link : (link.label ?? link.command ?? "");
      assert.ok(label, "status help should have a see-also label");
      assert.ok(statusHelp.includes(label), `status help should render see-also link ${label}`);
    }
  });
});
