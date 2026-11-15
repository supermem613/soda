import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  VERSION,
  createRouteOption,
  createRouteProgram,
  lazyAction,
  parseRouteProgram
} from "./chunk-YROMYJWU.js";
import "./chunk-WRK4INEN.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import "./chunk-RV4J47W2.js";
import {
  isObjectOrNull,
  isRuntimeFunction
} from "./chunk-2XO6535U.js";
import "./chunk-HXGHUAAV.js";

// src/cli-routes/meta.ts
function extractCommandOpts(args) {
  const maybeCommand = (
    /* SAFETY: asserted as { opts?: () => JsonObject; parent?: { opts?: () => JsonObject } } | undefined. */
    args[1]
  );
  if (maybeCommand && isRuntimeFunction(maybeCommand.opts)) {
    const merged = {};
    let current = maybeCommand;
    while (current) {
      if (isRuntimeFunction(current.opts)) {
        const currentOpts = current.opts();
        Object.assign(merged, currentOpts);
      }
      current = /* SAFETY: asserted as typeof maybeCommand | undefined. */
      current.parent;
    }
    return merged;
  }
  const first = args[0];
  if (first && isObjectOrNull(first) && !Array.isArray(first)) {
    return first;
  }
  return {};
}
function buildRouteProgram(globals) {
  const program = createRouteProgram();
  const doctorCmd = program.command("doctor").description("Health check: verify environment and configuration").action(lazyAction(async () => {
    const { doctorCommand } = await import("./doctor-57LRLYVM.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      (() => {
        return doctorCommand({ fix: false }, globals);
      })
    );
  }));
  doctorCmd.command("fix").description("Repair safe workspace issues, including stale unreachable undo residue").action(lazyAction(async () => {
    const { doctorCommand } = await import("./doctor-57LRLYVM.js");
    return () => doctorCommand({ fix: true }, globals);
  }));
  program.command("repair").description("Preview or execute a safe default-stream repair").addOption(createRouteOption("-n", "preview the repair plan without opening a durable transaction", "preview")).addOption(createRouteOption("-p", "publish the repaired tip after verification", "publish")).action(lazyAction(async () => {
    const { registerRepair } = await import("./repair-VOQHDT7B.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      ((...args) => {
        const opts = (
          /* SAFETY: asserted as AssertionContract. */
          extractCommandOpts(args)
        );
        return registerRepair(globals)(void 0, { preview: opts.preview === true, publish: opts.publish === true });
      })
    );
  }));
  program.command("schema [path...]").description("Emit the machine-readable command catalog").addOption(createRouteOption("-s", "Return only version, command count, and command paths", "summary")).action(lazyAction(async () => {
    const { schemaCommand } = await import("./schema-PPZJDX2B.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      ((pathArgs, opts) => schemaCommand(
        /* SAFETY: asserted as string[] | undefined. */
        pathArgs ?? [],
        /* SAFETY: asserted as AssertionContract2. */
        opts,
        VERSION,
        globals.host ?? productionHost
      ))
    );
  }));
  program.command("update").description("Self-update: git pull, npm install, and rebuild sd").action(lazyAction(async () => {
    const { updateCommand } = await import("./update-XTMNIEHA.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      (() => updateCommand())
    );
  }));
  program.command("config [op] [args...]").description("Get, set, list, import, and manage repo-default soda configuration").addOption(createRouteOption("-p", "use the user profile config (~/.sd/config.json)", "profile")).addOption(createRouteOption("-e", "use the current workspace config (<repo>/.sd/config.json)", "workspace")).addOption(createRouteOption("-g", "include the source scope and file for values", "showOrigin")).addOption(createRouteOption("-n", "preview config repo-defaults apply without writing workspace config", "dryRun")).action(lazyAction(async () => {
    const { registerConfig } = await import("./config-7ADFYJEE.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerConfig(globals)
    );
  }));
  program.command("journal [op]").description("Inspect, export, or import the local journal operation history").addOption(createRouteOption("-m <n>", "maximum operations for list/undoable/redoable (default: 50)", "limit")).addOption(createRouteOption("-s <iso>", "filter records at or after an ISO timestamp", "since")).addOption(createRouteOption("-c <name>", "filter by command name", "command")).addOption(createRouteOption("-t <ok|error>", "filter by end status", "status")).addOption(createRouteOption("-o <file>", "export: write the journal archive", "output")).addOption(createRouteOption("-i <file>", "import: read the journal archive", "from")).action(lazyAction(async () => {
    const { registerJournal } = await import("./journal-UWOESQI3.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerJournal(globals)
    );
  }));
  program.command("report [op] [zip]").description("Create or inspect a diagnostic report bundle").action(lazyAction(async () => {
    const { registerReport } = await import("./report-DFPFIC6B.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      ((...args) => {
        return registerReport(globals)(
          /* SAFETY: asserted as string | undefined. */
          args[0],
          /* SAFETY: asserted as string | undefined. */
          args[1]
        );
      })
    );
  }));
  program.command("recovery [op]").description("Inspect, export, or import soda recovery state").addOption(createRouteOption("-o <file>", "export: output state archive path", "output")).addOption(createRouteOption("-i <file>", "import: input state archive path", "from")).action(lazyAction(async () => {
    const { registerRecovery } = await import("./recovery-SERTKU6R.js");
    return (
      /* SAFETY: asserted as CommandAction. */
      registerRecovery(globals)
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
