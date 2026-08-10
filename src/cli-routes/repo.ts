// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import { Option, type Command } from "commander";
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, parseRouteProgram, lazyAction, type CommandAction } from "../cli/route-runner.js";

function createNoHooksOption(): Option {
  const option = new Option("--no-hooks", "skip lifecycle hooks for this command");
  option.negate = false;
  option.defaultValue = false;
  option.attributeName = () => "noHooks";
  Object.defineProperty(option, "isBoolean", { value: () => true });
  return option;
}

export function buildRouteProgram(globals: SdGlobalOpts): Command {
  const program = createRouteProgram();

  program
    .command("init [path]")
    .description("Initialize a git repository in the target directory")
    .action(lazyAction(async () => {
      const { registerInit } = await import("../commands/init.js");
      return registerInit(globals) as CommandAction;
    }));

  program
    .command("uninit")
    .description("Remove soda-managed git interlock state and the repo workspace")
    .action(lazyAction(async () => {
      const { registerUninit } = await import("../commands/uninit.js");
      return registerUninit(globals) as CommandAction;
    }));

  program
    .command("connect <remote> [path]")
    .description("Connect an existing repository to a local or bare remote")
    .action(lazyAction(async () => {
      const { registerConnect } = await import("../commands/connect.js");
      return registerConnect(globals) as CommandAction;
    }));

  program
    .command("clone <remote> [path]")
    .description("Clone a local or bare remote into a new working repository")
    .action(lazyAction(async () => {
      const { registerClone } = await import("../commands/clone.js");
      return registerClone(globals) as CommandAction;
    }));

  program
    .command("pull [branch]")
    .description("Reconcile inbound: the current branch, or adopt/integrate a remote branch into the current stream")
    .option("-r <remote>", "remote to reconcile against (default: 'origin')")
    .option("-n", "preview without applying")
    .option("-f", "force overwrite of local changes")
    .option("--fetch-only", "fetch remote-tracking refs only; leave HEAD and the working tree unchanged")
    .addOption(createNoHooksOption())
    .action(lazyAction(async () => {
      const { registerPull } = await import("../commands/pull.js");
      return registerPull(globals) as CommandAction;
    }));

  program
    .command("push [branch]")
    .description("Publish the current branch, or publish/bind the current stream to a remote branch")
    .option("-r <remote>", "remote to publish to (default: 'origin')")
    .option("-n", "preview without pushing")
    .option("--target <branch>", "explicit integration target branch for a named stream")
    .action(lazyAction(async () => {
      const { registerPush } = await import("../commands/push.js");
      return registerPush(globals) as CommandAction;
    }));

  program
    .command("clean")
    .description("Remove untracked files from the working tree (recovery snapshot written first)")
    .option("-n", "preview the files that would be removed; delete nothing")
    .option("-x", "also remove ignored files")
    .action(lazyAction(async () => {
      const { registerClean } = await import("../commands/clean.js");
      return registerClean(globals) as CommandAction;
    }));

  program
    .command("sync")
    .description("Reconcile inbound and publish the current branch (pull + push)")
    .option("-r <remote>", "remote to reconcile against (default: 'origin')")
    .option("-f", "force overwrite of local changes")
    .option("-n", "preview without applying")
    .addOption(createNoHooksOption())
    .allowExcessArguments(true)
    .action(lazyAction(async () => {
      const { registerSync } = await import("../commands/sync.js");
      return ((cmdOpts: unknown, command: { args: string[] }) =>
        registerSync(globals)(command.args, cmdOpts as { f?: boolean; n?: boolean; r?: string; noHooks?: boolean })) as CommandAction;
    }));

  program
    .command("rewind <path@rev>")
    .description("Rewind a single file to a past revision (HEAD unmoved)")
    .option("-n", "preview without rewinding")
    .option("-f", "rewind even when the file is opened")
    .action(lazyAction(async () => {
      const { registerRewind } = await import("../commands/rewind.js");
      return registerRewind(globals) as CommandAction;
    }));

  program
    .command("merge [stream]")
    .description("Merge a local stream into the current stream, or --abort / --continue an in-flight merge")
    .option("-f", "force the merge even with opened files")
    .option("--abort", "abort an in-flight merge and restore the pre-merge state")
    .option("--continue", "finalize an in-flight merge once its conflicts are resolved")
    .action(lazyAction(async () => {
      const { registerMerge } = await import("../commands/merge.js");
      return registerMerge(globals) as CommandAction;
    }));

  program
    .command("stream [name]")
    .description("List streams, create/switch/delete a named stream, or compact unpushed history on the current stream")
    .option("-d", "delete the named stream")
    .option("-c, --compact", "collapse unpushed commits on the current stream onto a verified base tip")
    .option("-n", "with -c/--compact: preview without rewriting")
    .option("--reason <text>", "with -c/--compact: required reason recorded in the replacement commit")
    .option("--base <rev>", "with -c/--compact: tip to collapse onto (default: upstream / lastPushedTip)")
    .option("--threshold <bytes>", "with -c/--compact: oversized blob scan threshold in bytes")
    .addOption(createNoHooksOption())
    .action(lazyAction(async () => {
      const { registerStream } = await import("../commands/stream.js");
      return registerStream(globals) as CommandAction;
    }));

  return program;
}

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = buildRouteProgram(globals);
  await parseRouteProgram(program, remaining, globals);
}
