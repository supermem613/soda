import type { SdGlobalOpts } from "../domain/types.js";
import { renderCommandHelp, type HelpOutputForm } from "../cli/help-format.js";
import { productionHost } from "../platform/host.js";

/**
 * sd help [topic] shows help for a command or topic. Help and usage screens
 * are the one text surface soda keeps. The root command owns the top-level
 * layout, and registry metadata renders per-command help.
 */
function resolveHelpOutput(globals: SdGlobalOpts): HelpOutputForm {
  const host = /* SAFETY: asserted as { isTTY?: boolean; columns?: number } | undefined. */ globals.host as { isTTY?: boolean; columns?: number } | undefined;
  return {
    columns: host?.columns ?? process.stderr.columns,
    isTTY: host?.isTTY ?? process.stderr.isTTY === true,
  };
}

export function registerHelp(globals: SdGlobalOpts, program: { commands: ReadonlyArray<{ name(): string; helpInformation?: () => string }> ; helpInformation(): string }) {
  return async (topic: string | undefined) => {
    const io = globals.host ?? productionHost;
    if (!topic) {
      io.err(program.helpInformation());
      return;
    }
    const sub = program.commands.find((c) => c.name() === topic);
    if (!sub) {
      io.err(`unknown topic: ${topic}\n`);
      io.setExitCode(1);
      return;
    }
    const helpText = renderCommandHelp(topic, resolveHelpOutput(globals));
    io.err(helpText);
  };
}
