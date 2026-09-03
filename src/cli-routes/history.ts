// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import type { Command } from "commander";
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, createRouteOption, parseRouteProgram, lazyAction, type CommandAction } from "../cli/route-runner.js";

export function buildRouteProgram(globals: SdGlobalOpts): Command {
  const program = createRouteProgram();

  program
    .command("files <pattern...>")
    .description("List files in the depot matching pattern(s)")
    .action(lazyAction(async () => {
      const { registerFiles } = await import("../commands/files.js");
      return /* SAFETY: asserted as CommandAction. */ registerFiles(globals) as CommandAction;
    }));

  program
    .command("print <files...>")
    .description("Print contents of file(s) at a given revision (#have by default)")
    .option("-q", "quiet header")
    .action(lazyAction(async () => {
      const { registerPrint } = await import("../commands/print.js");
      return /* SAFETY: asserted as CommandAction. */ registerPrint(globals) as CommandAction;
    }));

  program
    .command("describe <cls...>")
    .description("Describe one or more changelists (submitted = commit)")
    .action(lazyAction(async () => {
      const { registerDescribe } = await import("../commands/describe.js");
      return /* SAFETY: asserted as CommandAction. */ registerDescribe(globals) as CommandAction;
    }));

  program
    .command("annotate <path>")
    .description("Per-line blame for a file (path@rev for a specific revision)")
    .action(lazyAction(async () => {
      const { registerAnnotate } = await import("../commands/annotate.js");
      return /* SAFETY: asserted as CommandAction. */ registerAnnotate(globals) as CommandAction;
    }));

  program
    .command("reword [commit-ish]")
    .description("Reword a pending changelist description or rewrite the current HEAD commit")
    .addOption(createRouteOption("-c <cl>", "reword a pending changelist instead of a commit", "change"))
    .addOption(createRouteOption("-d <description>", "new description", "description"))
    .action(lazyAction(async () => {
      const { registerReword } = await import("../commands/reword.js");
      return /* SAFETY: asserted as CommandAction. */ registerReword(globals) as CommandAction;
    }));

  program
    .command("history")
    .description("Consolidated code history: your streams and a bounded submitted tail")
    .option("-m <count>", "max number of submitted changes to include")
    .action(lazyAction(async () => {
      const { registerHistory } = await import("../commands/history.js");
      return /* SAFETY: asserted as CommandAction. */ registerHistory(globals) as CommandAction;
    }));

  program
    .command("filelog <files...>")
    .description("Show revision history for file(s)")
    .option("-m <count>", "max revisions per file")
    .option("-s <text>", "show revisions where the literal text occurrence count changes")
    .option("-l <start,end>", "trace an evolving one-based inclusive line range")
    .action(lazyAction(async () => {
      const { registerFilelog } = await import("../commands/filelog.js");
      return /* SAFETY: asserted as CommandAction. */ registerFilelog(globals) as CommandAction;
    }));

  const labelCmd = program
    .command("label [name]")
    .description("Create, annotate, or delete a label (git tag)")
    .addOption(createRouteOption("-d <msg>", "create an annotated label with this message", "message"))
    .action(lazyAction(async () => {
      const { registerLabel } = await import("../commands/label.js");
      return /* SAFETY: asserted as CommandAction. */ registerLabel(globals) as CommandAction;
    }));
  labelCmd
    .command("delete <name>")
    .description("Delete a label")
    .action(lazyAction(async () => {
      const { registerLabel } = await import("../commands/label.js");
      const command = registerLabel(globals);
      return /* SAFETY: asserted as CommandAction. */ ((name: string) => command(name, { delete: true })) as CommandAction;
    }));

  program
    .command("labels [pattern]")
    .description("List labels (git tags) matching optional substring pattern")
    .action(lazyAction(async () => {
      const { registerLabels } = await import("../commands/label.js");
      return /* SAFETY: asserted as CommandAction. */ registerLabels(globals) as CommandAction;
    }));
 
  program
    .command("undo <eventId>")
    .description("Undo a specific undoable sd operation in this workspace by event ID")
    .addOption(createRouteOption("-n", "preview the targeted undo event without restoring state", "dryRun"))
    .action(lazyAction(async () => {
      const { registerUndo } = await import("../commands/undoRedo.js");
      return /* SAFETY: asserted as CommandAction. */ registerUndo(globals) as CommandAction;
    }));
  
  program
    .command("redo <eventId>")
    .description("Redo a specific operation undone by sd undo by event ID")
    .addOption(createRouteOption("-n", "preview the targeted redo event without restoring state", "dryRun"))
    .action(lazyAction(async () => {
      const { registerRedo } = await import("../commands/undoRedo.js");
      return /* SAFETY: asserted as CommandAction. */ registerRedo(globals) as CommandAction;
    }));
 
  return program;
}

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = buildRouteProgram(globals);
  await parseRouteProgram(program, remaining, globals);
}
