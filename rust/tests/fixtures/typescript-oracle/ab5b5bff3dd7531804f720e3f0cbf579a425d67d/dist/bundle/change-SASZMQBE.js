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

// src/cli-routes/change.ts
function buildRouteProgram(globals) {
  const program = createRouteProgram();
  program.command("revert [files...]").description("Discard pending changes for file(s)").option("-c <cl>", "filter by changelist").option("-a", "revert all opened files (use with -c to limit to one CL)").option("-f", "force-resolve a case collision by rewriting HEAD to drop the colliding index entry").action(lazyAction(async () => {
    const { registerRevert } = await import("./revert-25OCCWDI.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerRevert(globals)
    );
  }));
  program.command("assign <files...>").description("Move opened files between pending changelists").option("-c <cl>", "target changelist").option("-d <description>", "set/update the target changelist description when files are assigned").action(lazyAction(async () => {
    const { registerAssign } = await import("./assign-YYBLQ3LB.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerAssign(globals)
    );
  }));
  program.command("chunk <spec>").description("Assign changed lines of a file to a changelist (file:start-end)").option("-c <cl>", "target changelist").option("-d", "unassign the chunk(s) back to default").action(lazyAction(async () => {
    const { registerChunk } = await import("./chunk-7VQLYKQP.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerChunk(globals)
    );
  }));
  program.command("resolve <file>").description("Clear a carried conflict after reconciling the file").addOption(createRouteOption("-a <ref>", "accept one side of the conflict by ref (a stream, origin/<branch>, or 'base')", "accept")).addOption(createRouteOption("-c <id>", "accept just one conflict chunk by id (from 'sd conflicts -c'); requires -a", "chunk")).addOption(createRouteOption("-u", "accept the current side of the conflict", "current")).addOption(createRouteOption("-i", "accept the incoming side of the conflict", "incoming")).addOption(createRouteOption("-b", "accept the base side of the conflict", "base")).action(lazyAction(async () => {
    const { registerResolve } = await import("./resolve-CH6A3GGO.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerResolve(globals)
    );
  }));
  program.command("continue").description("Continue the active conflict transaction after resolution").action(lazyAction(async () => {
    const { registerContinue } = await import("./continue-4LRTH65U.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerContinue(globals)
    );
  }));
  program.command("abort").description("Abort the active conflict transaction").action(lazyAction(async () => {
    const { registerAbort } = await import("./abort-7NEGUWRF.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerAbort(globals)
    );
  }));
  program.command("submit").description("Submit a pending changelist as a git commit").option("-c <cl>", "changelist to submit (default: 'default')").option("-d <description>", "override changelist description").action(lazyAction(async () => {
    const { registerSubmit } = await import("./submit-NT6ZMWYJ.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerSubmit(globals)
    );
  }));
  program.command("unsubmit").description("Unsubmit the last local submit, or the complete unpublished range to the authoritative base").addOption(createRouteOption("-a", "unsubmit the complete verified unpublished range, including merge commits", "all")).addOption(createRouteOption("-n", "preview the range validation and aggregate reopen plan without changing state", "dryRun")).action(lazyAction(async () => {
    const { registerUnsubmit } = await import("./unsubmit-WLYVIF23.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerUnsubmit(globals)
    );
  }));
  const changeCmd = program.command("change [cl]").description("Create, delete, or protect/unprotect a named pending changelist").addOption(createRouteOption("-b <cl>", "mark the specified pending changelist as protected from submit", "blockSubmit")).addOption(createRouteOption("-a <cl>", "remove submit protection from the specified pending changelist", "allowSubmit")).addOption(createRouteOption("-d <reason>", "optional reason to record when blocking submit", "message")).action(lazyAction(async () => {
    const { registerChange } = await import("./change-SJKVJE7S.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerChange(globals)
    );
  }));
  changeCmd.command("delete <cl>").description("Delete the specified pending changelist").action(lazyAction(async () => {
    const { registerChange } = await import("./change-SJKVJE7S.js");
    const command = registerChange(globals);
    return (
      /* SAFETY: asserted as CommandAction. */
      ((cl) => command(cl, { delete: true }))
    );
  }));
  const shelf = program.command("shelf").description("Manage shelf archives for pending changelists");
  shelf.command("save [cl]").description("Save the opened files in a pending changelist as a shelf (omitted cl: non-empty default, else sole non-empty CL)").action(lazyAction(async () => {
    const { registerShelveSave } = await import("./shelve-W5V4EVUH.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerShelveSave(globals)
    );
  }));
  shelf.command("list").description("List existing shelves").action(lazyAction(async () => {
    const { registerShelveList } = await import("./shelve-W5V4EVUH.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerShelveList(globals)
    );
  }));
  shelf.command("show [id]").description("Show the files in a shelf (omitted id: sole shelf)").action(lazyAction(async () => {
    const { registerShelveShow } = await import("./shelve-W5V4EVUH.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerShelveShow(globals)
    );
  }));
  shelf.command("restore [id]").description("Restore a shelf into a pending changelist (omitted id: sole shelf)").option("-c <cl>", "target changelist (default: default)").addOption(createRouteOption("-k", "keep the shelf after restoring instead of consuming it", "keep")).option("-f", "take shelved WIP whole-file instead of 3-way merging onto current HEAD").addOption(createRouteOption("-n", "preview the restore merge plan without changing the workspace", "dryRun")).addOption(createRouteOption("-d <text>", "describe the planned restore actions; requires -n", "explain")).action(lazyAction(async () => {
    const { registerShelfRestore } = await import("./shelfRestore-ZZVHRELE.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerShelfRestore(globals)
    );
  }));
  shelf.command("delete <id>").description("Delete a shelf").action(lazyAction(async () => {
    const { registerShelveDelete } = await import("./shelve-W5V4EVUH.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerShelveDelete(globals)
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
