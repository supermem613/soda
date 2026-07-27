// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, parseRouteProgram, lazyAction, type CommandAction } from "../cli/route-runner.js";
import { renderSidequestHelp } from "../cli/sidequest-help.js";

function parseOwnerFromRemaining(remaining: string[]): string | undefined {
  const literal = remaining.indexOf("--owner");
  if (literal >= 0 && literal + 1 < remaining.length) {
    return remaining[literal + 1];
  }
  const equals = remaining.find((arg) => arg.startsWith("--owner="));
  if (equals) {
    return equals.slice("--owner=".length);
  }
  return undefined;
}

function parseAllFromRemaining(remaining: string[]): boolean {
  return remaining.includes("--all");
}

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();

  const sidequestCmd = program
    .command("sidequest [op] [name]")
    .description("Manage sidequests (disposable local worktrees bound to a stream). Run `sd sidequest` for the subcommand list.")
    .option("--root <dir>", "directory to create the sidequest worktree under")
    .option("--setup <mode>", "start: dependency bootstrap mode (auto|install|off); default from sidequest.setup config")
    .option("--from-stream <stream>", "start: create the sidequest worktree from an existing bound stream instead of forking a new child stream")
    .option("--to <tip>", "recover: reset the sidequest stream to this known-good tip")
    .option("--owner <id>", "associate an opaque owner id with the sidequest for owner-scoped list/abandon/finish")
    .option("--all", "finish: fold every sidequest in this repo")
    .option("-d, --description <text>", "finish: use this authored description as the merge subject and body")
    .option("--sparse <paths...>", "start: create a sparse worktree with the given in-cone paths; overrides sidequest.sparse")
    .option("--dry-run", "finish: report the finish plan without mutating")
    .option("--force", "finish: skip the configured finish check and record the bypass on the merge commit")
    .option("-f", "force abandon even if the sidequest has uncommitted work")
    .action(lazyAction(async () => {
      const { registerSidequest } = await import("../commands/sidequest.js");
      const command = registerSidequest(globals) as CommandAction;
      const owner = parseOwnerFromRemaining(remaining);
      return (async (op: string | undefined, name: string | undefined, cmdOpts: { owner?: string; sparse?: string[]; description?: string; all?: boolean } = {}) => {
        const all = Boolean(cmdOpts.all) || parseAllFromRemaining(remaining);
        return command(op, name, { ...cmdOpts, owner: cmdOpts.owner ?? owner, all, description: cmdOpts.description });
      }) as CommandAction;
    }));
  sidequestCmd.helpInformation = () => renderSidequestHelp();

  await parseRouteProgram(program, remaining, globals);
}
