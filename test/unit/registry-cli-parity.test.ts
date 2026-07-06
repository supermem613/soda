// Durable registry parity guard: the registry (src/registry.ts) is the source of
// truth for `sd schema`, docs, and generated agent prompts, so it MUST mirror the
// real commander CLI surface. These tests build the actual program and diff it
// against commandSpecs in both directions, so any future command or switch that
// is added to the CLI without a registry entry (the exact drift that hid `sd
// merge` and resolve's --accept/--chunk from `sd schema`) fails the build.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { buildProgram } from "../../src/cli-main.js";
import { commandSpecs } from "../../src/registry.js";

// commander adds -h/--help to every command and -V/--version to the root; the
// registry models those as globalFlags, not per-command flags, so they are not
// expected on individual command entries.
const GLOBAL_FLAGS = new Set(["-h", "--help", "-V", "--version"]);

const program = buildProgram({});
const topLevelSpecs = commandSpecs.filter((c) => c.path.length === 1);

function specFor(name: string) {
  return topLevelSpecs.find((c) => c.path[0] === name);
}

// The registry tokens a commander option may be cataloged under: its short and/or
// long form (e.g. "-f", "--accept"), with any value placeholder already stripped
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
            gaps.push(`${cmd.name()} ${token}`);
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

  it("catalogs the sidequest sparse-worktree switch in the registry", () => {
    const sidequest = specFor("sidequest");
    assert.ok(sidequest, "sidequest command missing from registry");
    const flagNames = new Set(sidequest!.input.flags.map((flag) => flag.name));
    assert.ok(flagNames.has("--sparse"), "registry omits sidequest --sparse");
  });
});
