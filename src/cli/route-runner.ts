import { Command, Option, type OutputConfiguration } from "commander";
import { formatRawError, type StructuredErrorEnvelopeDetails } from "../formatters/index.js";
import { productionHost, ExitSignal } from "../platform/host.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { moduleDir, readSodaVersion } from "../platform/installRoot.js";
import { isRuntimeNumber, isRuntimeString } from "../domain/runtime-type.js";

export const VERSION = readSodaVersion(moduleDir(import.meta.url));

type CommanderAction = Parameters<Command["action"]>[0];
export type CommandAction = CommanderAction;

// Route modules must not statically import their sibling command modules. If
// they did, running any one command in a route would load every command in that
// route plus the chunk and merge engines those commands import. sd status is the
// clearest case. The shell prompt runs it on every render, so it must stay lean
// and do only local work. lazyAction defers a command module import until that
// command is actually invoked.
export function lazyAction(load: () => Promise<CommandAction>): CommanderAction {
  return async function (this: Command, ...args: unknown[]) {
    const action = await load();
    await action.apply(this, args);
  };
}

export function createRouteProgram(): Command {
  const program = new Command();
  program.configureHelp({ helpWidth: 80 });
  program
    .name("sd")
    .description("Agent-first version control for ordinary git repos")
    .helpOption("-h")
    .version(VERSION, "-V");
  return program;
}

export function createRouteOption(flags: string, description: string, attributeName: string): Option {
  const option = new Option(flags, description);
  option.attributeName = () => attributeName;
  return option;
}

function isHelpRequest(args: readonly string[]): boolean {
  for (const arg of args) {
    if (arg === "--") {
      return false;
    }
    if (arg === "help" || arg === "-h") {
      return true;
    }
  }
  return false;
}

function resolveRouteCommandName(remaining: readonly string[]): string | undefined {
  for (const arg of remaining) {
    if (arg === "--") {
      break;
    }
    if (arg.startsWith("-")) {
      continue;
    }
    return arg;
  }
  return undefined;
}

function extractMissingParameter(message: string): string | undefined {
  const match = message.match(/missing (?:required )?(?:argument|option) ['"]?([^'"]+)['"]?/i);
  return match?.[1];
}

function buildUsageErrorDetails(remaining: readonly string[], message: string): StructuredErrorEnvelopeDetails {
  const details: StructuredErrorEnvelopeDetails = {};
  const missingParameter = extractMissingParameter(message);
  if (missingParameter) {
    details.missingParameter = missingParameter;
  }
  const commandName = resolveRouteCommandName(remaining);
  if (commandName) {
    details.schema = `sd schema ${commandName}`;
  }
  return details;
}

// exitOverride and configureOutput are per-command and are NOT inherited by
// subcommands. A parse error raised on a nested subcommand, for example an
// unknown flag passed to a shelf subcommand, would otherwise reach commander's
// default handler and hard-call process.exit, bypassing the JSON error
// envelope. Walk the whole command tree so an error at any depth surfaces the
// envelope instead.
export function applyExitOverride(command: Command, output: OutputConfiguration): void {
  command.exitOverride();
  command.configureOutput(output);
  for (const sub of command.commands) {
    applyExitOverride(sub, output);
  }
}

export async function parseRouteProgram(program: Command, remaining: string[], globals: SdGlobalOpts): Promise<void> {
  const host = globals.host ?? productionHost;
  const helpRequest = isHelpRequest(remaining);
  const textExemptCodes = new Set([
    "commander.help",
    "commander.helpDisplayed",
    "commander.version",
  ]);
  const jsonOutput = {
    writeOut: (str: string) => helpRequest ? host.err(str) : host.out(str),
    writeErr: () => {},
  };

  applyExitOverride(program, jsonOutput);

  await program.parseAsync(["node", "sd", ...remaining]).catch((err) => {
    // An ExitSignal means a command funnel already emitted its result and
    // signalled the exit code in-process; let it reach runCli unchanged instead
    // of misreading it as an internal error here.
    if (err instanceof ExitSignal) {
      throw err;
    }
    const e = /* SAFETY: asserted as { code?: string; exitCode?: number; message?: string }. */ err as { code?: string; exitCode?: number; message?: string };
    const isCommanderError = isRuntimeString(e.code) && e.code.startsWith("commander.");
    if (isCommanderError && textExemptCodes.has(e.code!)) {
      host.exit(e.exitCode ?? 0);
    }
    if (isCommanderError) {
      const message = (e.message ?? String(err)).replace(/^error:\s*/i, "").trim();
      const commandName = resolveRouteCommandName(remaining);
      host.out(
        formatRawError(
          commandName ?? "sd",
          `soda: ${message}`,
          "Run 'sd help' for usage.",
          buildUsageErrorDetails(remaining, message),
        ),
      );
      host.exit(isRuntimeNumber(e.exitCode) && e.exitCode !== 0 ? e.exitCode : 1);
    }
    const msg = err instanceof Error ? err.message : String(err);
    host.err(`soda: internal error: ${msg}\n`);
    host.exit(2);
  });
}
