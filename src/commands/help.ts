import type { Command } from "commander";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd help [topic] shows help for a command or topic. Help and usage screens
 * are the one text surface soda keeps. The root command owns the top-level
 * layout, and commander still renders per-command help.
 */
export function registerHelp(_globals: SdGlobalOpts, program: Command) {
  return async (topic: string | undefined) => {
    if (!topic) {
      process.stdout.write(program.helpInformation());
      return;
    }
    const sub = program.commands.find((c) => c.name() === topic);
    if (!sub) {
      process.stderr.write(`unknown topic: ${topic}\n`);
      process.exitCode = 1;
      return;
    }
    process.stdout.write(sub.helpInformation());
  };
}
