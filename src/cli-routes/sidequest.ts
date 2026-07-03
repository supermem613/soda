// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, parseRouteProgram, lazyAction, type CommandAction } from "../cli/route-runner.js";
import { renderSidequestHelp } from "../cli/sidequest-help.js";

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();

  const sidequestCmd = program
    .command("sidequest [op] [name]")
    .description("Manage sidequests (disposable local worktrees bound to a stream). Run `sd sidequest` for the subcommand list.")
    .option("--root <dir>", "directory to create the sidequest worktree under")
    .option("--setup <mode>", "start: dependency bootstrap mode (auto|install|off); default from sidequest.setup config")
    .option("--to <tip>", "recover: reset the sidequest stream to this known-good tip")
    .option("--dry-run", "finish: report the finish plan without mutating")
    .option("-f", "force abandon even if the sidequest has uncommitted work")
    .action(lazyAction(async () => {
      const { registerSidequest } = await import("../commands/sidequest.js");
      return registerSidequest(globals) as CommandAction;
    }));
  sidequestCmd.helpInformation = () => renderSidequestHelp();

  await parseRouteProgram(program, remaining, globals);
}
