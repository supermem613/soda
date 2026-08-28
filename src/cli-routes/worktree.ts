// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import type { Command } from "commander";
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, createRouteOption, parseRouteProgram, lazyAction, type CommandAction } from "../cli/route-runner.js";

export function buildRouteProgram(globals: SdGlobalOpts): Command {
  const program = createRouteProgram();

  program
    .command("opened [path]")
    .description("List opened files grouped by pending changelist; pass a path to scope to one subtree")
    .option("-c <cl>", "filter by changelist")
    .option("-a", "list all changelists")
    .action(lazyAction(async () => {
      const { registerOpened } = await import("../commands/opened.js");
      return /* SAFETY: asserted as CommandAction. */ registerOpened(globals) as CommandAction;
    }));

  program
    .command("status")
    .description("Fast local snapshot: branch, changelists, opened files, conflicts, and freshness tokens")
    .addOption(createRouteOption("-s", "Return only data.summary; omit the per-file, conflicts, caseCollisions, and diagnostics arrays", "summary"))
    .action(lazyAction(async () => {
      const { registerStatus } = await import("../commands/status.js");
      return /* SAFETY: asserted as CommandAction. */ registerStatus(globals) as CommandAction;
    }));

  program
    .command("diff [files...]")
    .description("Diff opened files against have-revision")
    .option("-c <cl>", "filter by pending changelist or committed change")
    .addOption(createRouteOption("-s <name>", "show the aggregate stream base-to-tip bundle as a read-only preview (. = current stream)", "stream"))
    .addOption(createRouteOption("-i <rev>", "diff the committed range from this revision (read-only)", "from"))
    .addOption(createRouteOption("-t <rev>", "end revision for -i range diff (default: HEAD)", "to"))
    .addOption(createRouteOption("-p <file>", "diff the contents of a DPK pack (read-only)", "fromDpk"))
    .action(lazyAction(async () => {
      const { registerDiff } = await import("../commands/diff.js");
      return /* SAFETY: asserted as CommandAction. */ registerDiff(globals) as CommandAction;
    }));

  program
    .command("chunks [file]")
    .description("List the per-chunk ownership of opened text files")
    .action(lazyAction(async () => {
      const { registerChunks } = await import("../commands/chunks.js");
      return /* SAFETY: asserted as CommandAction. */ registerChunks(globals) as CommandAction;
    }));

  program
    .command("conflicts")
    .description("List carried conflicts recorded by a stream pull")
    .addOption(createRouteOption("-c", "List one record per conflict chunk (the per-chunk view)", "chunks"))
    .action(lazyAction(async () => {
      const { registerConflicts } = await import("../commands/conflicts.js");
      return /* SAFETY: asserted as CommandAction. */ registerConflicts(globals) as CommandAction;
    }));

  return program;
}

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = buildRouteProgram(globals);
  await parseRouteProgram(program, remaining, globals);
}
