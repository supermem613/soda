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

// src/cli-routes/worktree.ts
function buildRouteProgram(globals) {
  const program = createRouteProgram();
  program.command("opened [path]").description("List opened files grouped by pending changelist; pass a path to scope to one subtree").option("-c <cl>", "filter by changelist").option("-a", "list all changelists").action(lazyAction(async () => {
    const { registerOpened } = await import("./opened-6LFH4AIN.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerOpened(globals)
    );
  }));
  program.command("status").description("Fast local snapshot: branch, changelists, opened files, conflicts, and freshness tokens").addOption(createRouteOption("-s", "Return only data.summary; omit the per-file, conflicts, caseCollisions, and diagnostics arrays", "summary")).action(lazyAction(async () => {
    const { registerStatus } = await import("./status-TUX4WTR5.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerStatus(globals)
    );
  }));
  program.command("diff [files...]").description("Diff opened files against have-revision").option("-c <cl>", "filter by pending changelist or committed change").addOption(createRouteOption("-s <name>", "show the aggregate stream base-to-tip bundle as a read-only preview (. = current stream)", "stream")).addOption(createRouteOption("-i <rev>", "diff the committed range from this revision (read-only)", "from")).addOption(createRouteOption("-t <rev>", "end revision for -i range diff (default: HEAD)", "to")).addOption(createRouteOption("-p <file>", "diff the contents of a DPK pack (read-only)", "fromDpk")).action(lazyAction(async () => {
    const { registerDiff } = await import("./diff-FNXXHID7.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerDiff(globals)
    );
  }));
  program.command("chunks [file]").description("List the per-chunk ownership of opened text files").action(lazyAction(async () => {
    const { registerChunks } = await import("./chunks-ALNJ2ABQ.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerChunks(globals)
    );
  }));
  program.command("conflicts").description("List carried conflicts recorded by a stream pull").addOption(createRouteOption("-c", "List one record per conflict chunk (the per-chunk view)", "chunks")).action(lazyAction(async () => {
    const { registerConflicts } = await import("./conflicts-KGL6LST7.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerConflicts(globals)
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
