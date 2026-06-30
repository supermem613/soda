import { classifyCliDispatch, loadCliRoute } from "./dispatch.js";
import { ExitSignal, type PlatformHost } from "../platform/host.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { maybeWriteBlackboxSentinel } from "../runtime.js";

/**
 * In-process entry that never calls process.exit so a test harness can run many
 * commands in one process and capture output. `overrides` lets an in-process
 * caller pin globals that have no CLI flag, e.g. workingDir, so the command
 * acts on a chosen directory without mutating process.cwd().
 */
function deriveCommandName(argv: readonly string[]): string | null {
  for (const token of argv) {
    if (token === "--") {
      break;
    }
    if (!token.startsWith("-")) {
      return token;
    }
  }
  return null;
}

export async function runCli(
  argv: string[],
  host: PlatformHost,
  overrides: Partial<SdGlobalOpts> = {},
): Promise<number> {
  try {
    const dispatch = classifyCliDispatch(argv);
    const globals = { ...dispatch.globals, ...overrides, host };
    const command = deriveCommandName(argv);
    if (dispatch.kind === "route") {
      const { runCliRoute } = await loadCliRoute(dispatch.route);
      await runCliRoute(globals, dispatch.remaining);
    } else {
      const { runMainCli } = await import("../cli-main.js");
      await runMainCli(globals, dispatch.remaining);
    }
    maybeWriteBlackboxSentinel(command, globals, host);
    return host.exitCode();
  } catch (err) {
    if (err instanceof ExitSignal) {
      return err.code;
    }
    throw err;
  }
}
