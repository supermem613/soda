// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, parseRouteProgram, lazyAction, type CommandAction } from "../cli/route-runner.js";

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();

  program
    .command("files <pattern...>")
    .description("List files in the depot matching pattern(s)")
    .action(lazyAction(async () => {
      const { registerFiles } = await import("../commands/files.js");
      return registerFiles(globals) as CommandAction;
    }));

  program
    .command("print <files...>")
    .description("Print contents of file(s) at a given revision (#have by default)")
    .option("-q", "quiet header")
    .action(lazyAction(async () => {
      const { registerPrint } = await import("../commands/print.js");
      return registerPrint(globals) as CommandAction;
    }));

  program
    .command("describe <cls...>")
    .description("Describe one or more changelists (submitted = commit)")
    .action(lazyAction(async () => {
      const { registerDescribe } = await import("../commands/describe.js");
      return registerDescribe(globals) as CommandAction;
    }));

  program
    .command("changes [pattern...]")
    .description("List submitted changelists matching pattern(s)")
    .option("-m <count>", "max number of changes to list")
    .option("-u <user>", "filter by author (substring match against name or email)")
    .action(lazyAction(async () => {
      const { registerChanges } = await import("../commands/changes.js");
      return registerChanges(globals) as CommandAction;
    }));

  program
    .command("log")
    .description("Smartlog: your streams and their unpushed stacks")
    .action(lazyAction(async () => {
      const { registerLog } = await import("../commands/log.js");
      return registerLog(globals) as CommandAction;
    }));

  program
    .command("filelog <files...>")
    .description("Show revision history for file(s)")
    .option("-m <count>", "max revisions per file")
    .action(lazyAction(async () => {
      const { registerFilelog } = await import("../commands/filelog.js");
      return registerFilelog(globals) as CommandAction;
    }));

  program
    .command("label <name>")
    .description("Create, annotate, or delete a label (git tag)")
    .option("-o", "delete the label instead of creating")
    .option("-t <msg>", "create an annotated label with this message")
    .action(lazyAction(async () => {
      const { registerLabel } = await import("../commands/label.js");
      return registerLabel(globals) as CommandAction;
    }));

  program
    .command("labels [pattern]")
    .description("List labels (git tags) matching optional substring pattern")
    .action(lazyAction(async () => {
      const { registerLabels } = await import("../commands/label.js");
      return registerLabels(globals) as CommandAction;
    }));
 
  program
    .command("undo <eventId>")
    .description("Undo a specific undoable sd operation in this workspace by event ID")
    .option("--dry-run", "preview the targeted undo event without restoring state")
    .action(lazyAction(async () => {
      const { registerUndo } = await import("../commands/undoRedo.js");
      return registerUndo(globals) as CommandAction;
    }));
  
  program
    .command("redo <eventId>")
    .description("Redo a specific operation undone by sd undo by event ID")
    .option("--dry-run", "preview the targeted redo event without restoring state")
    .action(lazyAction(async () => {
      const { registerRedo } = await import("../commands/undoRedo.js");
      return registerRedo(globals) as CommandAction;
    }));
 
  await parseRouteProgram(program, remaining, globals);
}
