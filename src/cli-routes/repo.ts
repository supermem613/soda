import type { SdGlobalOpts } from "../domain/types.js";
import { registerBranch } from "../commands/branch.js";
import { registerGoto } from "../commands/goto.js";
import { registerMerge } from "../commands/merge.js";
import { registerPull } from "../commands/pull.js";
import { registerPush } from "../commands/push.js";
import { registerRestore } from "../commands/restore.js";
import { registerStream } from "../commands/stream.js";
import { registerSwitch } from "../commands/switch.js";
import { registerSync } from "../commands/sync.js";
import { createRouteProgram, parseRouteProgram } from "../cli/route-runner.js";

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();

  program
    .command("pull [branch]")
    .description("Reconcile inbound: the current branch, or adopt/integrate a remote branch into the current stream")
    .option("-r <remote>", "remote to reconcile against (default: 'origin')")
    .option("-n", "preview without applying")
    .option("-f", "force overwrite of local changes")
    .action(registerPull(globals));

  program
    .command("push [branch]")
    .description("Publish the current branch, or publish/bind the current stream to a remote branch")
    .option("-r <remote>", "remote to publish to (default: 'origin')")
    .option("-n", "preview without pushing")
    .action(registerPush(globals));

  program
    .command("sync")
    .description("Reconcile inbound and publish the current branch (pull + push)")
    .option("-r <remote>", "remote to reconcile against (default: 'origin')")
    .option("-f", "force overwrite of local changes")
    .option("-n", "preview without applying")
    .allowExcessArguments(true)
    .action((cmdOpts, command) => registerSync(globals)(command.args, cmdOpts));

  program
    .command("goto <rev>")
    .description("Move the whole workspace to a revision (detaches HEAD)")
    .option("-n", "preview without moving")
    .option("-f", "move even with opened files")
    .action(registerGoto(globals));

  program
    .command("restore <path@rev>")
    .description("Rewind a single file to a past revision (HEAD unmoved)")
    .option("-n", "preview without restoring")
    .option("-f", "restore even when the file is opened")
    .action(registerRestore(globals));

  program
    .command("merge [stream]")
    .description("Merge a local stream into the current stream, or --abort / --continue an in-flight merge")
    .option("-f", "force the merge even with opened files")
    .option("--abort", "abort an in-flight merge and restore the pre-merge state")
    .option("--continue", "finalize an in-flight merge once its conflicts are resolved")
    .action(registerMerge(globals));

  program
    .command("stream [name]")
    .description("List streams, or create/switch to a named stream (hidden line of work)")
    .option("-d", "delete the named stream")
    .action(registerStream(globals));

  program
    .command("branch [name]")
    .description("List, create, or delete branches")
    .option("-d <name>", "delete the named branch")
    .action(registerBranch(globals));

  program
    .command("switch <name>")
    .description("Switch to another branch (use -c to create it first)")
    .option("-c", "create the branch at HEAD before switching")
    .action(registerSwitch(globals));

  await parseRouteProgram(program, remaining);
}
