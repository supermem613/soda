import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  createRouteOption,
  createRouteProgram,
  lazyAction,
  parseRouteProgram
} from "./chunk-YROMYJWU.js";
import "./chunk-WRK4INEN.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-HXGHUAAV.js";

// src/cli-routes/history.ts
function buildRouteProgram(globals) {
  const program = createRouteProgram();
  program.command("files <pattern...>").description("List files in the depot matching pattern(s)").action(lazyAction(async () => {
    const { registerFiles } = await import("./files-QYGR2NR5.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerFiles(globals)
    );
  }));
  program.command("print <files...>").description("Print contents of file(s) at a given revision (#have by default)").option("-q", "quiet header").action(lazyAction(async () => {
    const { registerPrint } = await import("./print-T3UOXZ5V.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerPrint(globals)
    );
  }));
  program.command("describe <cls...>").description("Describe one or more changelists (submitted = commit)").action(lazyAction(async () => {
    const { registerDescribe } = await import("./describe-XEHN7GKG.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerDescribe(globals)
    );
  }));
  program.command("annotate <path>").description("Per-line blame for a file (path@rev for a specific revision)").action(lazyAction(async () => {
    const { registerAnnotate } = await import("./annotate-HLM3A4DT.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerAnnotate(globals)
    );
  }));
  program.command("reword [commit-ish]").description("Reword a pending changelist description or rewrite the current HEAD commit").addOption(createRouteOption("-c <cl>", "reword a pending changelist instead of a commit", "change")).addOption(createRouteOption("-d <description>", "new description", "description")).action(lazyAction(async () => {
    const { registerReword } = await import("./reword-YUF4VHS7.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerReword(globals)
    );
  }));
  program.command("history").description("Consolidated code history: your streams and a bounded submitted tail").option("-m <count>", "max number of submitted changes to include").action(lazyAction(async () => {
    const { registerHistory } = await import("./history-Q7ZCIMD4.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerHistory(globals)
    );
  }));
  program.command("filelog <files...>").description("Show revision history for file(s)").option("-m <count>", "max revisions per file").option("-s <text>", "show revisions where the literal text occurrence count changes").option("-l <start,end>", "trace an evolving one-based inclusive line range").action(lazyAction(async () => {
    const { registerFilelog } = await import("./filelog-UK73E5MX.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerFilelog(globals)
    );
  }));
  const labelCmd = program.command("label [name]").description("Create, annotate, or delete a label (git tag)").addOption(createRouteOption("-d <msg>", "create an annotated label with this message", "message")).action(lazyAction(async () => {
    const { registerLabel } = await import("./label-H2XWZXMA.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerLabel(globals)
    );
  }));
  labelCmd.command("delete <name>").description("Delete a label").action(lazyAction(async () => {
    const { registerLabel } = await import("./label-H2XWZXMA.js");
    const command = registerLabel(globals);
    return (
      /* SAFETY: asserted as CommandAction. */
      ((name) => command(name, { delete: true }))
    );
  }));
  program.command("labels [pattern]").description("List labels (git tags) matching optional substring pattern").action(lazyAction(async () => {
    const { registerLabels } = await import("./label-H2XWZXMA.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerLabels(globals)
    );
  }));
  program.command("undo <eventId>").description("Undo a specific undoable sd operation in this workspace by event ID").addOption(createRouteOption("-n", "preview the targeted undo event without restoring state", "dryRun")).action(lazyAction(async () => {
    const { registerUndo } = await import("./undoRedo-OB7MUTLI.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerUndo(globals)
    );
  }));
  program.command("redo <eventId>").description("Redo a specific operation undone by sd undo by event ID").addOption(createRouteOption("-n", "preview the targeted redo event without restoring state", "dryRun")).action(lazyAction(async () => {
    const { registerRedo } = await import("./undoRedo-OB7MUTLI.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerRedo(globals)
    );
  }));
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
