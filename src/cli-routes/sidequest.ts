// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, parseRouteProgram, lazyAction, type CommandAction } from "../cli/route-runner.js";

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();

  program
    .command("sidequest [op] [name]")
    .description("Start, list, diagnose, recover, finish, refresh, inspect or review sidequests, or abandon/locate a sidequest; finish --dry-run reports stream review commands and a successful finish emits a receipt with commit review commands")
    .option("--root <dir>", "directory to create the sidequest worktree under")
    .option("--setup <mode>", "start: dependency bootstrap mode (auto|install|off); default from sidequest.setup config")
    .option("--to <tip>", "recover: reset the sidequest stream to this known-good tip")
    .option("--dry-run", "finish: report the finish plan without mutating")
    .option("-f", "force abandon even if the sidequest has uncommitted work")
    .action(lazyAction(async () => {
      const { registerSidequest } = await import("../commands/sidequest.js");
      return registerSidequest(globals) as CommandAction;
    }));

  await parseRouteProgram(program, remaining, globals);
}
