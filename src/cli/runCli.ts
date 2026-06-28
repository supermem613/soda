import { classifyCliDispatch, loadCliRoute } from "./dispatch.js";
import { ExitSignal, type PlatformHost } from "../platform/host.js";

/**
 * In-process entry that never calls process.exit so a test harness can run many
 * commands in one process and capture output.
 */
export async function runCli(argv: string[], host: PlatformHost): Promise<number> {
  try {
    const dispatch = classifyCliDispatch(argv);
    const globals = { ...dispatch.globals, host };
    if (dispatch.kind === "route") {
      const { runCliRoute } = await loadCliRoute(dispatch.route);
      await runCliRoute(globals, dispatch.remaining);
    } else {
      const { runMainCli } = await import("../cli-main.js");
      await runMainCli(globals, dispatch.remaining);
    }
    return host.exitCode();
  } catch (err) {
    if (err instanceof ExitSignal) {
      return err.code;
    }
    throw err;
  }
}
