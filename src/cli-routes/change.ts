import type { SdGlobalOpts } from "../domain/types.js";
import { registerChange } from "../commands/change.js";
import { registerChunk } from "../commands/chunk.js";
import { registerReopen } from "../commands/reopen.js";
import { registerResolve } from "../commands/resolve.js";
import { registerRevert } from "../commands/revert.js";
import { registerShelve } from "../commands/shelve.js";
import { registerSubmit } from "../commands/submit.js";
import { registerUnshelve } from "../commands/unshelve.js";
import { createRouteProgram, parseRouteProgram } from "../cli/route-runner.js";

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();

  program
    .command("revert [files...]")
    .description("Discard pending changes for file(s)")
    .option("-c <cl>", "filter by changelist")
    .option("-a", "revert all opened files (use with -c to limit to one CL)")
    .action(registerRevert(globals));

  program
    .command("reopen <files...>")
    .description("Move opened files between pending changelists")
    .option("-c <cl>", "target changelist")
    .action(registerReopen(globals));

  program
    .command("chunk <spec>")
    .description("Assign changed lines of a file to a changelist (file:start-end)")
    .option("-c <cl>", "target changelist")
    .option("-d", "unassign the chunk(s) back to default")
    .action(registerChunk(globals));

  program
    .command("resolve <file>")
    .description("Clear a carried conflict after reconciling the file")
    .option("--accept <ref>", "accept one side of the conflict by ref (a stream, origin/<branch>, or 'base')")
    .option("--chunk <id>", "accept just one conflict chunk by id (from 'sd conflicts --chunks'); requires --accept")
    .action(registerResolve(globals));

  program
    .command("submit")
    .description("Submit a pending changelist as a git commit")
    .option("-c <cl>", "changelist to submit (default: 'default')")
    .option("-d <description>", "override changelist description")
    .action(registerSubmit(globals));

  program
    .command("change [cl]")
    .description("Create or delete a named pending changelist")
    .option("-d <cl>", "delete the specified pending changelist")
    .action(registerChange(globals));

  program
    .command("shelve")
    .description("Shelve files in a pending changelist")
    .option("-c <cl>", "shelve a specific changelist (default: 'default')")
    .option("-d", "delete shelf instead of creating")
    .action(registerShelve(globals));

  program
    .command("unshelve")
    .description("Restore shelved changes into a pending changelist")
    .option("-s <cl>", "shelf changelist source")
    .option("-c <cl>", "target changelist (default: 'default')")
    .action(registerUnshelve(globals));

  await parseRouteProgram(program, remaining);
}
