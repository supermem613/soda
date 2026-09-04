// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import { Option, type Command } from "commander";
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, createRouteOption, parseRouteProgram, lazyAction, type CommandAction } from "../cli/route-runner.js";

function createNoHooksOption(): Option {
  const option = new Option("-k", "skip lifecycle hooks for this command");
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
      return /* SAFETY: asserted as CommandAction. */ registerInit(globals) as CommandAction;
    }));

  program
    .command("uninit")
    .description("Remove soda-managed git interlock state and the repo workspace")
    .action(lazyAction(async () => {
      const { registerUninit } = await import("../commands/uninit.js");
      return /* SAFETY: asserted as CommandAction. */ registerUninit(globals) as CommandAction;
    }));

  program
    .command("connect <remote> [path]")
    .description("Connect an existing repository to a local or bare remote")
    .action(lazyAction(async () => {
      const { registerConnect } = await import("../commands/connect.js");
      return /* SAFETY: asserted as CommandAction. */ registerConnect(globals) as CommandAction;
    }));

  program
    .command("clone <remote> [path]")
    .description("Clone a local or bare remote into a new working repository")
    .action(lazyAction(async () => {
      const { registerClone } = await import("../commands/clone.js");
      return /* SAFETY: asserted as CommandAction. */ registerClone(globals) as CommandAction;
    }));

  program
    .command("pull [branch]")
    .description("Reconcile inbound: the current branch, or adopt/integrate a remote branch into the current stream")
    .option("-r <remote>", "remote to reconcile against (default: 'origin')")
    .option("-n", "preview without applying")
    .option("-f", "force overwrite of local changes")
    .addOption(createRouteOption("-e", "fetch remote-tracking refs only; leave HEAD and the working tree unchanged", "fetchOnly"))
    .addOption(createNoHooksOption())
    .action(lazyAction(async () => {
      const { registerPull } = await import("../commands/pull.js");
      return /* SAFETY: asserted as CommandAction. */ registerPull(globals) as CommandAction;
    }));

  program
    .command("push [branch]")
    .description("Publish the current branch, or publish/bind the current stream to a remote branch")
    .option("-r <remote>", "remote to publish to (default: 'origin')")
    .option("-n", "preview without pushing")
    .addOption(createRouteOption("-t <branch>", "explicit integration target branch for a named stream", "target"))
    .action(lazyAction(async () => {
      const { registerPush } = await import("../commands/push.js");
      return /* SAFETY: asserted as CommandAction. */ registerPush(globals) as CommandAction;
    }));

  program
    .command("clean")
    .description("Remove untracked files from the working tree (recovery snapshot written first)")
    .option("-n", "preview the files that would be removed; delete nothing")
    .option("-x", "also remove ignored files")
    .action(lazyAction(async () => {
      const { registerClean } = await import("../commands/clean.js");
      return /* SAFETY: asserted as CommandAction. */ registerClean(globals) as CommandAction;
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
      return /* SAFETY: asserted as CommandAction. */ (<TUnparsed>(cmdOpts: TUnparsed, command: { args: string[] }) =>
        registerSync(globals)(command.args, /* SAFETY: asserted as { f?: boolean; n?: boolean; r?: string; noHooks?: boolean }. */ cmdOpts as { f?: boolean; n?: boolean; r?: string; noHooks?: boolean })) as CommandAction;
    }));

  program
    .command("rewind <path@rev>")
    .description("Rewind a single file to a past revision (HEAD unmoved)")
    .option("-n", "preview without rewinding")
    .option("-f", "rewind even when the file is opened")
    .action(lazyAction(async () => {
      const { registerRewind } = await import("../commands/rewind.js");
      return /* SAFETY: asserted as CommandAction. */ registerRewind(globals) as CommandAction;
    }));

  const mergeCmd = program
    .command("merge [stream]")
    .description("Merge a local stream into the current stream, or abort / continue an in-flight merge")
    .option("-f", "force the merge even with opened files")
    .action(lazyAction(async () => {
      const { registerMerge } = await import("../commands/merge.js");
      return /* SAFETY: asserted as CommandAction. */ registerMerge(globals) as CommandAction;
    }));
  mergeCmd
    .command("abort")
    .description("Abort an in-flight merge and restore the pre-merge state")
    .action(lazyAction(async () => {
      const { registerMerge } = await import("../commands/merge.js");
      const command = registerMerge(globals);
      return () => command(undefined, { abort: true });
    }));
  mergeCmd
    .command("continue")
    .description("Finalize an in-flight merge once its conflicts are resolved")
    .action(lazyAction(async () => {
      const { registerMerge } = await import("../commands/merge.js");
      const command = registerMerge(globals);
      return () => command(undefined, { continue: true });
    }));

  const streamCmd = program
    .command("stream")
    .description("List streams, or manage them with create/switch/delete/bind/unbind/compact")
    .action(lazyAction(async () => {
      const { registerStream } = await import("../commands/stream.js");
      const command = registerStream(globals);
      return /* SAFETY: asserted as CommandAction. */ (() => command("list")) as CommandAction;
    }));
  streamCmd
    .command("create <name>")
    .description("Create a named stream and switch onto it (fails if the stream already exists)")
    .addOption(createNoHooksOption())
    .action(lazyAction(async () => {
      const { registerStream } = await import("../commands/stream.js");
      const command = registerStream(globals);
      return /* SAFETY: asserted as CommandAction. */ ((name: string, opts: { noHooks?: boolean } = {}) => command("create", name, opts)) as CommandAction;
    }));
  streamCmd
    .command("switch <name>")
    .description("Switch onto an existing named stream (fails if the stream is absent)")
    .addOption(createNoHooksOption())
    .action(lazyAction(async () => {
      const { registerStream } = await import("../commands/stream.js");
      const command = registerStream(globals);
      return /* SAFETY: asserted as CommandAction. */ ((name: string, opts: { noHooks?: boolean } = {}) => command("switch", name, opts)) as CommandAction;
    }));
  streamCmd
    .command("delete <name>")
    .description("Delete the named stream, switching to default first when needed")
    .addOption(createNoHooksOption())
    .action(lazyAction(async () => {
      const { registerStream } = await import("../commands/stream.js");
      const command = registerStream(globals);
      return /* SAFETY: asserted as CommandAction. */ ((name: string, opts: { noHooks?: boolean } = {}) => command("delete", name, opts)) as CommandAction;
    }));
  streamCmd
    .command("bind <target>")
    .description("Persist the current stream remote bind without writing Git upstream")
    .action(lazyAction(async () => {
      const { registerStream } = await import("../commands/stream.js");
      const command = registerStream(globals);
      return /* SAFETY: asserted as CommandAction. */ ((target: string) => command("bind", target)) as CommandAction;
    }));
  streamCmd
    .command("unbind")
    .description("Restore the default stream remoteBranch from the recorded repository default")
    .action(lazyAction(async () => {
      const { registerStream } = await import("../commands/stream.js");
      const command = registerStream(globals);
      return /* SAFETY: asserted as CommandAction. */ (() => command("unbind")) as CommandAction;
    }));
  streamCmd
    .command("compact")
    .description("Collapse unpushed commits on the current stream onto a verified base tip while keeping the tip tree")
    .option("-n", "preview without rewriting")
    .addOption(createRouteOption("-d <text>", "required reason recorded in the replacement commit (omit only with -n)", "reason"))
    .addOption(createRouteOption("-b <rev>", "tip to collapse onto (default: upstream / lastPushedTip)", "base"))
    .addOption(createRouteOption("-t <bytes>", "oversized blob scan threshold in bytes", "threshold"))
    .action(lazyAction(async () => {
      const { registerStream } = await import("../commands/stream.js");
      const command = registerStream(globals);
      return /* SAFETY: asserted as CommandAction. */ ((opts: { n?: boolean; reason?: string; base?: string; threshold?: string } = {}) =>
        command("compact", opts)) as CommandAction;
    }));

  return program;
}

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = buildRouteProgram(globals);
  await parseRouteProgram(program, remaining, globals);
}
