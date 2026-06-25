import { Command } from "commander";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const pkgPath = join(dirname(fileURLToPath(import.meta.url)), "..", "..", "package.json");
export const VERSION = (JSON.parse(readFileSync(pkgPath, "utf8")) as { version: string }).version;

export type CommandAction = (...args: unknown[]) => unknown;
type CommanderAction = Parameters<Command["action"]>[0];

// Route modules must not statically import their sibling command modules. If
// they did, running any one command in a route would load every command in that
// route plus the chunk and merge engines those commands import. sd status is the
// clearest case. The shell prompt runs it on every render, so it must stay lean
// and do only local work. lazyAction defers a command module import until that
// command is actually invoked.
export function lazyAction(load: () => Promise<CommandAction>): CommanderAction {
  return async (...args: unknown[]) => {
    const action = await load();
    await action(...args);
  };
}

export function createRouteProgram(): Command {
  const program = new Command();
  program.configureHelp({ helpWidth: 80 });
  program
    .name("sd")
    .description("Agent-first version control for ordinary git repos")
    .version(VERSION);
  return program;
}

export async function parseRouteProgram(program: Command, remaining: string[]): Promise<void> {
  const textExemptCodes = new Set([
    "commander.help",
    "commander.helpDisplayed",
    "commander.version",
  ]);
  const jsonOutput = {
    writeOut: (str: string) => process.stdout.write(str),
    writeErr: () => {},
  };

  program.exitOverride();
  program.configureOutput(jsonOutput);
  for (const sub of program.commands) {
    sub.exitOverride();
    sub.configureOutput(jsonOutput);
  }

  await program.parseAsync(["node", "sd", ...remaining]).catch((err) => {
    const e = err as { code?: string; exitCode?: number; message?: string };
    const isCommanderError = typeof e.code === "string" && e.code.startsWith("commander.");
    if (isCommanderError && textExemptCodes.has(e.code!)) {
      process.exit(e.exitCode ?? 0);
    }
    if (isCommanderError) {
      const message = (e.message ?? String(err)).replace(/^error:\s*/i, "").trim();
      process.stdout.write(
        JSON.stringify({ ok: false, command: "sd", error: `soda: ${message}`, hint: "Run 'sd help' for usage." }) + "\n",
      );
      process.exit(typeof e.exitCode === "number" && e.exitCode !== 0 ? e.exitCode : 1);
    }
    const msg = err instanceof Error ? err.message : String(err);
    process.stderr.write(`soda: internal error: ${msg}\n`);
    process.exit(2);
  });
}
