// This guard reads the command trees selected by the real dispatch seam and
// checks flag parity in both directions. registry-cli-parity.test.ts owns
// metadata and positional parity on cli-main's declarations instead.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import type { Command } from "commander";
import { buildProgram } from "../../src/cli-main.js";
import { classifyCliDispatch, type CliRoute } from "../../src/cli/dispatch.js";
import { buildRouteProgram as buildArtifactsProgram } from "../../src/cli-routes/artifacts.js";
import { buildRouteProgram as buildChangeProgram } from "../../src/cli-routes/change.js";
import { buildRouteProgram as buildHistoryProgram } from "../../src/cli-routes/history.js";
import { buildRouteProgram as buildMetaProgram } from "../../src/cli-routes/meta.js";
import { buildRouteProgram as buildRepoProgram } from "../../src/cli-routes/repo.js";
import { buildRouteProgram as buildSidequestProgram } from "../../src/cli-routes/sidequest.js";
import { buildRouteProgram as buildWorktreeProgram } from "../../src/cli-routes/worktree.js";
import type { SdGlobalOpts } from "../../src/domain/types.js";
import { commandSpecs } from "../../src/registry.js";

// The registry models these global flags on each command, while commander and
// argv preprocessing keep them outside each subcommand's options.
const GLOBAL_FLAGS = new Set(["-h", "--help", "-V", "--version", "--perf"]);

const topLevelSpecs = commandSpecs.filter((spec) => spec.path.length === 1);
const topLevelCommands = [...new Set(topLevelSpecs.map((spec) => spec.path[0]))];

function registryFlagsFor(command: string): Set<string> {
  // Compare the union for a command group because registry specs split flags
  // across the top-level command and its nested subcommands.
  const flags = new Set<string>();
  for (const spec of commandSpecs) {
    if (spec.path[0] !== command) {
      continue;
    }
    for (const flag of spec.input.flags) {
      if (!GLOBAL_FLAGS.has(flag.name)) {
        flags.add(flag.name);
      }
    }
  }
  return flags;
}

type ProgramBuilder = (globals: SdGlobalOpts) => Command;

const routeBuilders: Record<CliRoute, ProgramBuilder> = {
  artifacts: buildArtifactsProgram,
  change: buildChangeProgram,
  history: buildHistoryProgram,
  meta: buildMetaProgram,
  repo: buildRepoProgram,
  sidequest: buildSidequestProgram,
  worktree: buildWorktreeProgram,
};

function resolveTopLevelCommand(commandName: string): Command {
  const dispatch = classifyCliDispatch([commandName]);
  const globals: SdGlobalOpts = {};
  const program = dispatch.kind === "route"
    ? routeBuilders[dispatch.route](globals)
    : buildProgram(globals);
  const command = program.commands.find((candidate) => candidate.name() === commandName);
  assert.ok(command, `no real parser command resolved for top-level registry command ${commandName}`);
  return command;
}

function collectCommandFlags(command: Command): Set<string> {
  const flags = new Set<string>();
  for (const option of command.options) {
    for (const token of [option.short, option.long]) {
      if (token) {
        flags.add(token);
      }
    }
  }
  for (const subcommand of command.commands) {
    for (const flag of collectCommandFlags(subcommand)) {
      flags.add(flag);
    }
  }
  return flags;
}

function parserFlagsFor(commandName: string): Set<string> {
  return collectCommandFlags(resolveTopLevelCommand(commandName));
}

describe("registry / parser surface parity on the real dispatch path", () => {
  it("resolves every top-level registry command structurally", () => {
    const resolved = new Map(topLevelCommands.map((command) => [command, parserFlagsFor(command)]));
    assert.equal(resolved.size, topLevelCommands.length);
    assert.ok(resolved.get("sidequest")?.has("--owner"));
  });

  it("accepts every flag the registry advertises", () => {
    const phantom: string[] = [];
    for (const command of topLevelCommands) {
      const parserFlags = parserFlagsFor(command);
      for (const flag of registryFlagsFor(command)) {
        if (!parserFlags.has(flag)) {
          phantom.push(`${command}: registry advertises ${flag} but no parser declares it`);
        }
      }
    }
    assert.deepEqual(phantom, [], `registry flags 'sd schema' advertises that the CLI rejects: ${phantom.join("; ")}`);
  });

  it("catalogs every flag the real parser accepts", () => {
    const gaps: string[] = [];
    for (const command of topLevelCommands) {
      const registryFlags = registryFlagsFor(command);
      for (const flag of parserFlagsFor(command)) {
        if (!registryFlags.has(flag)) {
          gaps.push(`${command}: parser accepts ${flag} but the registry omits it`);
        }
      }
    }
    assert.deepEqual(gaps, [], `CLI options absent from src/registry.ts: ${gaps.join("; ")}`);
  });
});
