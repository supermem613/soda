import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  renderCommandHelp
} from "./chunk-T4OX5XQH.js";
import "./chunk-KDEFQEAM.js";
import {
  createRouteOption,
  createRouteProgram,
  lazyAction,
  parseRouteProgram
} from "./chunk-YROMYJWU.js";
import "./chunk-EZCOHMRZ.js";
import "./chunk-WRK4INEN.js";
import "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import {
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-HXGHUAAV.js";

// src/cli/sidequest-help.ts
function renderSidequestHelp(output) {
  return renderCommandHelp("sidequest", output);
}

// src/cli-routes/sidequest.ts
function parseOwnerFromRemaining(remaining) {
  const literal = remaining.indexOf("-o");
  if (literal >= 0 && literal + 1 < remaining.length) {
    return remaining[literal + 1];
  }
  return void 0;
}
function parseAllFromRemaining(remaining) {
  return remaining.includes("-a");
}
function parseRootArgs(command) {
  if (!command) {
    throw new Error("sidequest command invocation did not provide the parsed command");
  }
  let root = command;
  while (root.parent) {
    root = root.parent;
  }
  const rawArgs = "rawArgs" in root ? root.rawArgs : void 0;
  if (!Array.isArray(rawArgs) || rawArgs.length === 0 || !rawArgs.every((arg) => isRuntimeString(arg))) {
    throw new Error("sidequest command invocation did not provide raw arguments");
  }
  return rawArgs;
}
function buildRouteProgram(globals) {
  const program = createRouteProgram();
  const sidequestCmd = program.command("sidequest [op] [name]").description("Manage sidequests (disposable local worktrees bound to a stream). Run `sd sidequest` for the subcommand list.").addOption(createRouteOption("-r <dir>", "directory to create the sidequest worktree under", "root")).addOption(createRouteOption("-s <mode>", "start: dependency bootstrap mode (auto|install|off); default from sidequest.setup config", "setup")).addOption(createRouteOption("-e <stream>", "start: create the sidequest worktree from an existing bound stream instead of forking a new child stream", "fromStream")).addOption(createRouteOption("-t <tip>", "recover: reset the sidequest stream to this known-good tip", "to")).addOption(createRouteOption("-o <id>", "associate an opaque owner id with the sidequest for owner-scoped list/abandon/finish", "owner")).addOption(createRouteOption("-m <key=value>", "start: set an opaque metadata pair (repeatable); soda stores bounds only", "metadata")).addOption(createRouteOption("-p <key=value>", "metadata: set an opaque pair (repeatable)", "set")).addOption(createRouteOption("-u <key>", "metadata: remove a key (repeatable)", "unset")).addOption(createRouteOption("-i <key=value>", "metadata: CAS gate; each pair must equal the current bag value", "ifMatch")).addOption(createRouteOption("-x", "metadata: remove the entire opaque bag", "clear")).addOption(createRouteOption("-a", "finish: fold every sidequest in this repo", "all")).addOption(createRouteOption("-d <text>", "finish: use this authored description as the merge subject and body", "description")).addOption(createRouteOption("-z <paths...>", "start: create a sparse worktree with the given in-cone paths; overrides sidequest.sparse", "sparse")).addOption(createRouteOption("-n", "finish: report the finish plan without mutating", "dryRun")).addOption(createRouteOption("-f", "force abandon or finish despite safety checks", "force")).action(lazyAction(async () => {
    const { registerSidequest } = await import("./sidequest-RD6NSZED.js");
    const command = (
      /* SAFETY: asserted as CommandAction. */
      registerSidequest(globals)
    );
    return (
      /* SAFETY: asserted as CommandAction. */
      (async function(op, name, cmdOpts = {}, invokedCommand) {
        const rawArgs = parseRootArgs(invokedCommand);
        const owner = parseOwnerFromRemaining(rawArgs);
        const all = Boolean(cmdOpts.all) || parseAllFromRemaining(rawArgs);
        const metadata = cmdOpts.metadata === void 0 ? void 0 : Array.isArray(cmdOpts.metadata) ? cmdOpts.metadata : [cmdOpts.metadata];
        return command.call(invokedCommand ?? this, op, name, { ...cmdOpts, owner: cmdOpts.owner ?? owner, all, description: cmdOpts.description, metadata });
      })
    );
  }));
  sidequestCmd.helpInformation = () => renderSidequestHelp();
  return program;
}
async function runCliRoute(globals, remaining) {
  const program = buildRouteProgram(globals);
  await parseRouteProgram(program, remaining, globals);
}
export {
  buildRouteProgram,
  runCliRoute
};
