import type { Command } from "commander";
import { ResultSet } from "../domain/ResultSet.js";
import { formatResult } from "../formatters/index.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd help [topic] — show help for a command or topic.
 * Defers to commander for per-command help. With no topic, shows top-level.
 */
export function registerHelp(globals: SdGlobalOpts, program: Command) {
  return async (topic: string | undefined) => {
    const rs = new ResultSet("help");
    if (!topic) {
      const out = program.helpInformation();
      rs.addRecord([{ tag: "help", value: out }], out);
    } else {
      const sub = program.commands.find((c) => c.name() === topic);
      if (!sub) {
        rs.addRecord([{ tag: "error", value: `unknown topic: ${topic}` }], `unknown topic: ${topic}`);
      } else {
        const out = sub.helpInformation();
        rs.addRecord([{ tag: "help", value: out }], out);
      }
    }
    process.stdout.write(formatResult(rs, globals.outputFormat));
  };
}
