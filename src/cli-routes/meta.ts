// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import type { Command } from "commander";
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, createRouteOption, parseRouteProgram, lazyAction, VERSION, type CommandAction } from "../cli/route-runner.js";
import { productionHost } from "../platform/host.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeFunction } from "../domain/runtime-type.js";

function extractCommandOpts(args: unknown[]) {
  const maybeCommand = /* SAFETY: asserted as { opts?: () => JsonObject; parent?: { opts?: () => JsonObject } } | undefined. */ args[1] as { opts?: () => JsonObject; parent?: { opts?: () => JsonObject } } | undefined;
  if (maybeCommand && isRuntimeFunction(maybeCommand.opts)) {
    const merged = {};
    let current: typeof maybeCommand | undefined = maybeCommand;
    while (current) {
      if (isRuntimeFunction(current.opts)) {
        const currentOpts = current.opts();
        Object.assign(merged, currentOpts);
      }
      current = /* SAFETY: asserted as typeof maybeCommand | undefined. */ current.parent as typeof maybeCommand | undefined;
    }
    return merged;
  }
  const first = args[0];
  if (first && isObjectOrNull(first) && !Array.isArray(first)) {
    return first;
  }
  return {};
}

export function buildRouteProgram(globals: SdGlobalOpts): Command {
  const program = createRouteProgram();

  const doctorCmd = program
    .command("doctor")
    .description("Health check: verify environment and configuration")
    .action(lazyAction(async () => {
      const { doctorCommand } = await import("../commands/doctor.js");
      return /* SAFETY: asserted as CommandAction. */ (() => {
        return doctorCommand({ fix: false }, globals);
      }) as CommandAction;
    }));
  doctorCmd
    .command("fix")
    .description("Repair safe workspace issues, including stale unreachable undo residue")
    .action(lazyAction(async () => {
      const { doctorCommand } = await import("../commands/doctor.js");
      return () => doctorCommand({ fix: true }, globals);
    }));

  program
    .command("repair")
    .description("Preview or execute a safe default-stream repair")
    .addOption(createRouteOption("-n", "preview the repair plan without opening a durable transaction", "preview"))
    .addOption(createRouteOption("-p", "publish the repaired tip after verification", "publish"))
    .action(lazyAction(async () => {
      const { registerRepair } = await import("../commands/repair.js");
      return /* SAFETY: asserted as CommandAction. */ ((...args: unknown[]) => {
        type AssertionContract = { preview?: boolean; publish?: boolean };
const opts = /* SAFETY: asserted as AssertionContract. */ extractCommandOpts(args) as AssertionContract;
        return registerRepair(globals)(undefined, { preview: opts.preview === true, publish: opts.publish === true });
      }) as CommandAction;
    }));

  program
    .command("schema [path...]")
    .description("Emit the machine-readable command catalog")
    .addOption(createRouteOption("-s", "Return only version, command count, and command paths", "summary"))
    .action(lazyAction(async () => {
      const { schemaCommand } = await import("../commands/schema.js");
      type AssertionContract2 = { summary?: boolean };
return /* SAFETY: asserted as CommandAction. */ (<TUnparsed, TUnparsed1>(pathArgs: TUnparsed, opts: TUnparsed1) =>
        schemaCommand((/* SAFETY: asserted as string[] | undefined. */ pathArgs as string[] | undefined) ?? [], /* SAFETY: asserted as AssertionContract2. */ opts as AssertionContract2, VERSION, globals.host ?? productionHost)) as CommandAction;
    }));

  program
    .command("update")
    .description("Self-update: git pull, npm install, and rebuild sd")
    .action(lazyAction(async () => {
      const { updateCommand } = await import("../commands/update.js");
      return /* SAFETY: asserted as CommandAction. */ (() => updateCommand()) as CommandAction;
    }));

  program
    .command("config [op] [args...]")
    .description("Get, set, list, import, and manage repo-default soda configuration")
    .addOption(createRouteOption("-p", "use the user profile config (~/.sd/config.json)", "profile"))
    .addOption(createRouteOption("-e", "use the current workspace config (<repo>/.sd/config.json)", "workspace"))
    .addOption(createRouteOption("-g", "include the source scope and file for values", "showOrigin"))
    .addOption(createRouteOption("-n", "preview config repo-defaults apply without writing workspace config", "dryRun"))
    .action(lazyAction(async () => {
      const { registerConfig } = await import("../commands/config.js");
      return /* SAFETY: asserted as CommandAction. */ registerConfig(globals) as CommandAction;
    }));

  program
    .command("journal [op]")
    .description("Inspect, export, or import the local journal operation history")
    .addOption(createRouteOption("-m <n>", "maximum operations for list/undoable/redoable (default: 50)", "limit"))
    .addOption(createRouteOption("-s <iso>", "filter records at or after an ISO timestamp", "since"))
    .addOption(createRouteOption("-c <name>", "filter by command name", "command"))
    .addOption(createRouteOption("-t <ok|error>", "filter by end status", "status"))
    .addOption(createRouteOption("-o <file>", "export: write the journal archive", "output"))
    .addOption(createRouteOption("-i <file>", "import: read the journal archive", "from"))
    .action(lazyAction(async () => {
      const { registerJournal } = await import("../commands/journal.js");
      return /* SAFETY: asserted as CommandAction. */ registerJournal(globals) as CommandAction;
    }));
 
  program
    .command("report [op] [zip]")
    .description("Create or inspect a diagnostic report bundle")
    .action(lazyAction(async () => {
      const { registerReport } = await import("../commands/report.js");
      return /* SAFETY: asserted as CommandAction. */ ((...args: unknown[]) => {
        return registerReport(globals)(
          /* SAFETY: asserted as string | undefined. */ args[0] as string | undefined,
          /* SAFETY: asserted as string | undefined. */ args[1] as string | undefined,
        );
      }) as CommandAction;
    }));

  const recoveryCommand = program
    .command("recovery [op]")
    .description("Inspect, export, or import soda recovery state")
    .addOption(createRouteOption("-o <file>", "export: output state archive path", "output"))
    .addOption(createRouteOption("-i <file>", "import: input state archive path", "from"))
    .action(lazyAction(async () => {
      const { registerRecovery } = await import("../commands/recovery.js");
      return /* SAFETY: asserted as CommandAction. */ registerRecovery(globals) as CommandAction;
    }));

  recoveryCommand
    .command("adopt <operationId>")
    .description("Adopt a staged ownership operation without changing current work")
    .action(lazyAction(async () => {
      const { registerRecovery } = await import("../commands/recovery.js");
      return /* SAFETY: asserted as CommandAction. */ ((operationId: string, ...args: unknown[]) => {
        return registerRecovery(globals)("adopt", {
          operationId,
          ...extractCommandOpts(args),
        });
      }) as CommandAction;
    }));

  return program;
}

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = buildRouteProgram(globals);
  await parseRouteProgram(program, remaining, globals);
}
