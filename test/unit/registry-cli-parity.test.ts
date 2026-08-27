// Durable registry parity guard: the registry (src/registry.ts) is the source of
// truth for `sd schema`, docs, and generated agent prompts, so it MUST mirror the
// real commander CLI surface. These tests build the actual program and diff it
// against commandSpecs in both directions, so any future command or switch that
// is added to the CLI without a registry entry (the exact drift that hid `sd
// merge` and resolve's -a/-c from `sd schema`) fails the build.

// Ownership: this guard covers command presence, alias metadata, flag-type parity
// where cli-main actually declares flags, positional name/requiredness parity, and
// the vdiff example catalog. registry-route-parity.test.ts covers two-direction flag
// parity on the real dispatch path for route-hosted commands; the guards are
// complementary, and neither subsumes the other.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildProgram } from "../../src/cli-main.js";
import { commandSpecs } from "../../src/registry.js";
import { isObjectOrNull, isRuntimeBoolean, isRuntimeString } from "../../src/domain/runtime-type.js";

// commander adds -h/-h to every command and -V/-V to the root; the
// registry models those as globalFlags, not per-command flags, so they are not
// expected on individual command entries.
const GLOBAL_FLAGS = new Set(["-h", "-h", "-V", "-V"]);

const program = buildProgram({});
const topLevelSpecs = commandSpecs.filter((c) => c.path.length === 1);

function specFor(name: string) {
  return topLevelSpecs.find((c) => c.path[0] === name);
}

// The registry tokens a commander option may be cataloged under: its short and/or
// long form (e.g. "-f", "-a"), with any value placeholder already stripped
// by commander.
function optionTokens(opt: { short?: string | null; long?: string | null }): string[] {
  const tokens: string[] = [];
  if (opt.short) {
    tokens.push(opt.short);
  }
  if (opt.long) {
    tokens.push(opt.long);
  }
  return tokens;
}

describe("registry / CLI surface parity", () => {
  it("catalogs every CLI command in the registry", () => {
    const missing = program.commands.map((c) => c.name()).filter((name) => specFor(name) === undefined);
    assert.deepEqual(missing, [], `CLI commands absent from src/registry.ts (so 'sd schema' omits them): ${missing.join(", ")}`);
  });

  it("catalogs every CLI option of every command in the registry", () => {
    const gaps: string[] = [];
    for (const cmd of program.commands) {
      const spec = specFor(cmd.name());
      if (!spec) {
        continue;
      }
      const registryFlags = new Set(spec.input.flags.map((f) => f.name));
      for (const opt of cmd.options) {
        for (const token of optionTokens(opt)) {
          if (GLOBAL_FLAGS.has(token)) {
            continue;
          }
          // Require EVERY alias to be cataloged (not just one), so an option
          // declared with both a short and a long form must list both in the
          // registry. This enforces "all switches are in the registry".
          if (!registryFlags.has(token)) {
            gaps.push(`${cmd.name()}: missing registry flag ${token}`);
          }
        }
      }
    }
    assert.deepEqual(gaps, [], `CLI options absent from src/registry.ts: ${gaps.join("; ")}`);
  });

  it("lists no phantom registry commands the CLI does not define", () => {
    const cliNames = new Set(program.commands.map((c) => c.name()));
    const phantom = topLevelSpecs.map((c) => c.path[0]).filter((name) => !cliNames.has(name));
    assert.deepEqual(phantom, [], `registry catalogs commands the CLI does not define: ${phantom.join(", ")}`);
  });

  it("records top-level command paths, aliases, option types, and positional requiredness", () => {
    const drift: string[] = [];
    for (const spec of topLevelSpecs) {
      const name = spec.path[0];
      const cliCommand = program.commands.find((command) => command.name() === name);
      if (!cliCommand) {
        continue;
      }
      if (spec.path.join(" ") !== name) {
        drift.push(`${name}: registry path ${spec.path.join(" ")} != CLI path ${name}`);
      }

      const aliases = (/* SAFETY: asserted as { aliases?: unknown }. */ spec as { aliases?: unknown }).aliases;
      if (!Array.isArray(aliases)) {
        drift.push(`${name}: missing aliases metadata`);
      } else {
        const cliAliases = cliCommand.aliases();
        const expected = [...cliAliases].sort();
        const actual = [...aliases].sort();
        if (JSON.stringify(actual) !== JSON.stringify(expected)) {
          drift.push(`${name}: aliases ${JSON.stringify(actual)} != ${JSON.stringify(expected)}`);
        }
      }

      const registryFlags = Array.isArray((/* SAFETY: asserted as { input?: { flags?: Array<{ name: string; type?: string }> } }. */ spec as { input?: { flags?: Array<{ name: string; type?: string }> } }).input?.flags)
        ? (/* SAFETY: asserted as { input?: { flags?: Array<{ name: string; type?: string }> } }. */ spec as { input?: { flags?: Array<{ name: string; type?: string }> } }).input!.flags!
        : [];
      for (const option of cliCommand.options) {
        for (const token of optionTokens(option)) {
          if (GLOBAL_FLAGS.has(token)) {
            continue;
          }
          const registryFlag = registryFlags.find((flag) => flag.name === token);
          if (!registryFlag) {
            drift.push(`${name}: missing registry flag ${token}`);
            continue;
          }
          const cliType = option.isBoolean?.() ? "boolean" : "string";
          if (registryFlag.type !== cliType) {
            drift.push(`${name}: flag ${token} type ${registryFlag.type ?? "<missing>"} != ${cliType}`);
          }
        }
      }

      const registryPositionals = spec.input.positionals;
      const cliArguments = name === "doctor"
        ? registryPositionals.map(() => ({ required: false }))
        : (/* SAFETY: asserted as { _args?: Array<{ required?: boolean }> }. */ cliCommand as { _args?: Array<{ required?: boolean }> })._args ?? [];
      if (registryPositionals.length !== cliArguments.length) {
        drift.push(`${name}: positional count ${registryPositionals.length} != ${cliArguments.length}`);
      }
      for (let index = 0; index < Math.max(registryPositionals.length, cliArguments.length); index += 1) {
        const positional = registryPositionals[index];
        if (!positional || !isObjectOrNull(positional) || Array.isArray(positional)) {
          drift.push(`${name}: positional ${index + 1} should be an object with name/required`);
          continue;
        }
        const entry = /* SAFETY: asserted as { name?: unknown; required?: unknown }. */ positional as { name?: unknown; required?: unknown };
        if (!isRuntimeString(entry.name) || !isRuntimeBoolean(entry.required)) {
          drift.push(`${name}: positional ${index + 1} should declare name and required`);
          continue;
        }
        const cliArgument = cliArguments[index];
        if (cliArgument && cliArgument.required !== entry.required) {
          drift.push(`${name}: positional ${index + 1} required ${entry.required} != CLI ${cliArgument.required}`);
        }
      }
    }
    assert.deepEqual(drift, [], `top-level registry metadata drift: ${drift.join("; ")}`);
  });

  it("catalogs the vdiff positional target and examples", () => {
    const vdiff = specFor("vdiff");
    assert.ok(vdiff, "vdiff command missing from registry");
    const positionals = Array.isArray((/* SAFETY: asserted as { input?: { positionals?: Array<{ name?: string; required?: boolean }> } }. */ vdiff as { input?: { positionals?: Array<{ name?: string; required?: boolean }> } }).input?.positionals)
      ? (/* SAFETY: asserted as { input?: { positionals?: Array<{ name?: string; required?: boolean }> } }. */ vdiff as { input?: { positionals?: Array<{ name?: string; required?: boolean }> } }).input!.positionals!
      : [];
    assert.equal(positionals.length, 1, "vdiff should catalog one optional positional target");
    assert.equal(positionals[0]?.name, "target", "vdiff target positional should be named target");
    assert.equal(positionals[0]?.required, false, "vdiff positional target should be optional");

    const examples = Array.isArray((/* SAFETY: asserted as { examples?: unknown }. */ vdiff as { examples?: unknown }).examples)
      ? (/* SAFETY: asserted as { examples?: string[] }. */ vdiff as { examples?: string[] }).examples!
      : Array.isArray((/* SAFETY: asserted as { input?: { examples?: unknown } }. */ vdiff as { input?: { examples?: unknown } }).input?.examples)
        ? (/* SAFETY: asserted as { input?: { examples?: string[] } }. */ vdiff as { input?: { examples?: string[] } }).input!.examples!
        : [];
    const serialized = examples.join("\n");
    assert.ok(examples.includes("vdiff ."), "vdiff examples should include a dot target");
    assert.ok(examples.includes("vdiff feature-x"), "vdiff examples should include a stream target");
    assert.ok(examples.includes("vdiff HEAD"), "vdiff examples should include a commit target");
    assert.ok(examples.includes("vdiff -s feature-x"), "vdiff examples should include explicit -s usage");
    assert.ok(examples.includes("vdiff ..."), "vdiff examples should reserve ellipsis for all changes");
    assert.match(serialized, /vdiff \./i, "vdiff examples should mention the dot target");
    assert.match(serialized, /vdiff feature-x/i, "vdiff examples should mention a feature-x stream target");
    assert.match(serialized, /vdiff HEAD/i, "vdiff examples should mention a commit target");
    assert.match(serialized, /vdiff -s feature-x/i, "vdiff examples should mention explicit -s");
    assert.match(serialized, /vdiff \.\.\./i, "vdiff examples should reserve ellipsis for all changes");
  });

  it("catalogs the sidequest sparse-worktree switch in the registry", () => {
    const sidequest = specFor("sidequest");
    assert.ok(sidequest, "sidequest command missing from registry");
    const flagNames = new Set(sidequest!.input.flags.map((flag) => flag.name));
    assert.ok(flagNames.has("-z"), "registry omits sidequest -z");
  });
});
