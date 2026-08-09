// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import type { Command } from "commander";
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

function parseRootArgs(command: Command | undefined): string[] {
  if (!command) {
    throw new Error("sidequest command invocation did not provide the parsed command");
  }
  let root = command;
  while (root.parent) {
    root = root.parent;
  }
  const rawArgs = "rawArgs" in root ? root.rawArgs : undefined;
  if (!Array.isArray(rawArgs) || rawArgs.length === 0 || !rawArgs.every((arg) => typeof arg === "string")) {
    throw new Error("sidequest command invocation did not provide raw arguments");
  }
  return rawArgs;
}

export function buildRouteProgram(globals: SdGlobalOpts): Command {
  const program = createRouteProgram();

  const sidequestCmd = program
    .command("sidequest [op] [name]")
    .description("Manage sidequests (disposable local worktrees bound to a stream). Run `sd sidequest` for the subcommand list.")
    .option("--root <dir>", "directory to create the sidequest worktree under")
    .option("--setup <mode>", "start: dependency bootstrap mode (auto|install|off); default from sidequest.setup config")
    .option("--from-stream <stream>", "start: create the sidequest worktree from an existing bound stream instead of forking a new child stream")
    .option("--to <tip>", "recover: reset the sidequest stream to this known-good tip")
    .option("--owner <id>", "associate an opaque owner id with the sidequest for owner-scoped list/abandon/finish")
    .option("--metadata <key=value>", "start: set an opaque metadata pair (repeatable); soda stores bounds only")
    .option("--set <key=value>", "metadata: set an opaque pair (repeatable)")
    .option("--unset <key>", "metadata: remove a key (repeatable)")
    .option("--if-match <key=value>", "metadata: CAS gate; each pair must equal the current bag value")
    .option("--clear", "metadata: remove the entire opaque bag")
    .option("--all", "finish: fold every sidequest in this repo")
    .option("-d, --description <text>", "finish: use this authored description as the merge subject and body")
    .option("--sparse <paths...>", "start: create a sparse worktree with the given in-cone paths; overrides sidequest.sparse")
    .option("--dry-run", "finish: report the finish plan without mutating")
    .option("--force", "finish: skip the configured finish check and record the bypass on the merge commit")
    .option("-f", "force abandon even if the sidequest has uncommitted work")
    .action(lazyAction(async () => {
      const { registerSidequest } = await import("../commands/sidequest.js");
      const command = registerSidequest(globals) as CommandAction;
      return (async (op: string | undefined, name: string | undefined, cmdOpts: { owner?: string; sparse?: string[]; description?: string; all?: boolean; metadata?: string | string[] } = {}, invokedCommand?: Command) => {
        const rawArgs = parseRootArgs(invokedCommand);
        const owner = parseOwnerFromRemaining(rawArgs);
        const all = Boolean(cmdOpts.all) || parseAllFromRemaining(rawArgs);
        const metadata = cmdOpts.metadata === undefined
          ? undefined
          : Array.isArray(cmdOpts.metadata)
            ? cmdOpts.metadata
            : [cmdOpts.metadata];
        return command(op, name, { ...cmdOpts, owner: cmdOpts.owner ?? owner, all, description: cmdOpts.description, metadata });
      }) as CommandAction;
    }));
  sidequestCmd.helpInformation = () => renderSidequestHelp();

  return program;
}

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = buildRouteProgram(globals);
  await parseRouteProgram(program, remaining, globals);
}
