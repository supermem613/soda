import type { SdGlobalOpts } from "../domain/types.js";
import { registerChunks } from "../commands/chunks.js";
import { registerConflicts } from "../commands/conflicts.js";
import { registerDiff } from "../commands/diff.js";
import { registerOpened } from "../commands/opened.js";
import { registerStatus } from "../commands/status.js";
import { createRouteProgram, parseRouteProgram } from "../cli/route-runner.js";

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();

  program
    .command("opened")
    .description("List opened files grouped by pending changelist")
    .option("-c <cl>", "filter by changelist")
    .option("-a", "list all changelists")
    .action(registerOpened(globals));

  program
    .command("status")
    .description("Fast local snapshot: branch, changelists, opened files, conflicts, and freshness tokens")
    .action(registerStatus(globals));

  program
    .command("diff [files...]")
    .description("Diff opened files against have-revision")
    .option("-c <cl>", "filter by changelist")
    .action(registerDiff(globals));

  program
    .command("chunks [file]")
    .description("List the per-chunk ownership of opened text files")
    .action(registerChunks(globals));

  program
    .command("conflicts")
    .description("List carried conflicts recorded by a stream pull")
    .option("--chunks", "List one record per conflict chunk (the per-chunk view)")
    .action(registerConflicts(globals));

  await parseRouteProgram(program, remaining);
}
