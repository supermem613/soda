import type { Command } from "commander";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd help [topic] — show help for a command or topic. Help and usage screens
 * are the one text surface soda keeps (everything else is JSON); commander
 * renders them, so this writes them through verbatim.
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
