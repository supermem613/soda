import assert from "node:assert/strict";
import test from "node:test";
import { Command } from "commander";
import { isRuntimeFunction } from "../../src/domain/runtime-type.js";

import { buildProgram } from "../../src/cli-main.js";
import { COMMAND_ROUTES } from "../../src/cli/dispatch.js";

// Route-hosted declarations remain in cli-main because formatTopLevelHelp and
// `sd help <topic>` read program.commands. classifyCliDispatch routes execution
// through cli-routes, so top-level options/actions here are dead duplicate parse
// surfaces.

function routedCommand(program: Command, name: string): Command | undefined {
  return program.commands.find((command) => command.name() === name);
}

function optionTokens(command: Command): string[] {
  return command.options
    .flatMap((option) => [option.short, option.long])
    .filter((token): token is string => token !== undefined);
}

function hasActionHandler(command: Command): boolean {
  return isRuntimeFunction((/* SAFETY: asserted as Command & { _actionHandler?: unknown }. */ command as Command & { _actionHandler?: unknown })._actionHandler);
}

test("action detection fails closed when commander registers a handler", () => {
  const command = new Command("probe").action(() => undefined);
  assert.equal(hasActionHandler(command), true);
});

test("every routed command remains present in cli-main for the help index", () => {
  const program = buildProgram({});

  for (const commandName of COMMAND_ROUTES.keys()) {
    assert.ok(routedCommand(program, commandName), `missing routed command: ${commandName}`);
  }
});

test("every routed command keeps stable usage in cli-main", () => {
  const program = buildProgram({});

  for (const commandName of COMMAND_ROUTES.keys()) {
    const command = routedCommand(program, commandName);
    assert.ok(command, `missing routed command: ${commandName}`);
    assert.match(command.usage(), /^\[options\]/, `unstable usage for ${commandName}`);
    if (commandName === "shelf") {
      assert.match(command.usage(), /\[command\]/, "shelf usage must include [command]");
    }
  }
});

test("route-hosted commands are declared in cli-main as help-index shells only", () => {
  const program = buildProgram({});
  const offenders = [];

  // COMMAND_ROUTES dispatches top-level commands. Nested declarations remain
  // responsible for help usage such as `shelf [command]`.
  for (const commandName of COMMAND_ROUTES.keys()) {
    const command = routedCommand(program, commandName);
    assert.ok(command, `missing routed command: ${commandName}`);
    const options = optionTokens(command);
    const action = hasActionHandler(command);
    if (options.length > 0 || action) {
      offenders.push({ command: commandName, options, action });
    }
  }

  assert.deepEqual(
    offenders,
    [],
    "cli-main.ts declares a dead parse surface for commands src/cli/dispatch.ts routes elsewhere: ",
  );
});
