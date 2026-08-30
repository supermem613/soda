import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import type { Command } from "commander";
import { buildProgram } from "../../src/cli-main.js";
import { classifyCliDispatch } from "../../src/cli/dispatch.js";
import { renderCommandHelp } from "../../src/cli/help-format.js";
import { buildRouteProgram as buildArtifactsProgram } from "../../src/cli-routes/artifacts.js";
import { buildRouteProgram as buildChangeProgram } from "../../src/cli-routes/change.js";
import { buildRouteProgram as buildHistoryProgram } from "../../src/cli-routes/history.js";
import { buildRouteProgram as buildMetaProgram } from "../../src/cli-routes/meta.js";
import { buildRouteProgram as buildRepoProgram } from "../../src/cli-routes/repo.js";
import { buildRouteProgram as buildSidequestProgram } from "../../src/cli-routes/sidequest.js";
import { buildRouteProgram as buildWorktreeProgram } from "../../src/cli-routes/worktree.js";
import type { SdGlobalOpts } from "../../src/domain/types.js";
import { commandSpecs } from "../../src/registry.js";

const GLOBAL_FLAGS = new Set(["-h", "-V", "--help", "--version"]);

const routeBuilders = {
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
  assert.ok(command, `no parser for ${commandName}`);
  return command;
}

function optionTokens(opt: { short?: string | null; long?: string | null }): string[] {
  return [opt.short, opt.long].filter((token): token is string => Boolean(token));
}

function optionPlaceholder(opt: { flags: string }): string | undefined {
  const match = opt.flags.match(/<([^>]+)>/);
  return match?.[1];
}

describe("help vs live CLI surface", () => {
  it("renders every live parent string-flag placeholder", () => {
    const gaps: string[] = [];
    const topLevel = commandSpecs.filter((spec) => spec.path.length === 1);
    for (const spec of topLevel) {
      const name = spec.path[0];
      const command = resolveTopLevelCommand(name);
      const help = renderCommandHelp(name, { isTTY: false });
      const flagsSection = help.split("Flags\n")[1]?.split("\n\n")[0] ?? "";
      for (const option of command.options) {
        const placeholder = optionPlaceholder(option);
        if (!placeholder) {
          continue;
        }
        for (const token of optionTokens(option)) {
          if (GLOBAL_FLAGS.has(token)) {
            continue;
          }
          const expected = `${token} <${placeholder}>`;
          if (!flagsSection.includes(expected)) {
            gaps.push(`${name}: missing ${expected}`);
          }
        }
      }
    }
    assert.deepEqual(gaps, [], gaps.join("; "));
  });

  it("declares a help argument summary for every positional", () => {
    const gaps: string[] = [];
    for (const spec of commandSpecs) {
      const declared = new Map((spec.arguments ?? []).map((argument) => [argument.name, argument.summary]));
      for (const positional of spec.input.positionals) {
        const summary = declared.get(positional.name)?.trim() ?? "";
        if (summary.length === 0) {
          gaps.push(`${spec.path.join(" ")}: missing arguments summary for ${positional.name}`);
        }
      }
    }
    assert.deepEqual(gaps, [], gaps.join("; "));
  });
});
