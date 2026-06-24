import type { SdGlobalOpts } from "../domain/types.js";
import { registerChanges } from "../commands/changes.js";
import { registerDescribe } from "../commands/describe.js";
import { registerFilelog } from "../commands/filelog.js";
import { registerFiles } from "../commands/files.js";
import { registerLabel, registerLabels } from "../commands/label.js";
import { registerLog } from "../commands/log.js";
import { registerPrint } from "../commands/print.js";
import { registerUndo } from "../commands/undo.js";
import { createRouteProgram, parseRouteProgram } from "../cli/route-runner.js";

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();

  program
    .command("files <pattern...>")
    .description("List files in the depot matching pattern(s)")
    .action(registerFiles(globals));

  program
    .command("print <files...>")
    .description("Print contents of file(s) at a given revision (#have by default)")
    .option("-q", "quiet header")
    .action(registerPrint(globals));

  program
    .command("describe <cls...>")
    .description("Describe one or more changelists (submitted = commit)")
    .option("-s", "short (no diff)")
    .action(registerDescribe(globals));

  program
    .command("changes [pattern...]")
    .description("List submitted changelists matching pattern(s)")
    .option("-m <count>", "max number of changes to list")
    .option("-u <user>", "filter by author (substring match against name or email)")
    .action(registerChanges(globals));

  program
    .command("log")
    .description("Smartlog: your streams and their unpushed stacks")
    .action(registerLog(globals));

  program
    .command("filelog <files...>")
    .description("Show revision history for file(s)")
    .option("-m <count>", "max revisions per file")
    .action(registerFilelog(globals));

  program
    .command("label <name>")
    .description("Create, annotate, or delete a label (git tag)")
    .option("-o", "delete the label instead of creating")
    .option("-t <msg>", "create an annotated label with this message")
    .action(registerLabel(globals));

  program
    .command("labels [pattern]")
    .description("List labels (git tags) matching optional substring pattern")
    .action(registerLabels(globals));

  program
    .command("undo <change>")
    .description("Undo a previously submitted changelist into a new pending CL")
    .option("-f", "overwrite later submitted changes to the affected files with parent content")
    .action(registerUndo(globals));

  await parseRouteProgram(program, remaining);
}
