import type { Command } from "commander";
import type { SdGlobalOpts } from "../domain/types.js";
import { productionHost } from "../platform/host.js";

/**
 * sd help [topic] shows help for a command or topic. Help and usage screens
 * are the one text surface soda keeps. The root command owns the top-level
 * layout, and commander still renders per-command help.
 */
export function registerHelp(globals: SdGlobalOpts, program: Command) {
  return async (topic: string | undefined) => {
    const io = globals.host ?? productionHost;
    if (!topic) {
      io.out(program.helpInformation());
      return;
    }
    const sub = program.commands.find((c) => c.name() === topic);
    if (!sub) {
      io.err(`unknown topic: ${topic}\n`);
      io.setExitCode(1);
      return;
    }
    io.out(sub.helpInformation());
  };
}
