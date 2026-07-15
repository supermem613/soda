// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, parseRouteProgram, lazyAction, VERSION, type CommandAction } from "../cli/route-runner.js";
import { productionHost } from "../platform/host.js";

function extractCommandOpts(args: unknown[]): Record<string, unknown> {
  const maybeCommand = args[1] as { opts?: () => Record<string, unknown>; parent?: { opts?: () => Record<string, unknown> } } | undefined;
  if (maybeCommand && typeof maybeCommand.opts === "function") {
    const merged: Record<string, unknown> = {};
    let current: typeof maybeCommand | undefined = maybeCommand;
    while (current) {
      if (typeof current.opts === "function") {
        const currentOpts = current.opts();
        Object.assign(merged, currentOpts);
      }
      current = current.parent as typeof maybeCommand | undefined;
    }
    return merged;
  }
  const first = args[0];
  if (first && typeof first === "object" && !Array.isArray(first)) {
    return first as Record<string, unknown>;
  }
  return {};
}

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const program = createRouteProgram();

  program
    .command("doctor")
    .description("Health check: verify environment and configuration")
    .option("--fix", "reclaim stray sidequest worktree dirs not backed by a live sidequest")
    .action(lazyAction(async () => {
      const { doctorCommand } = await import("../commands/doctor.js");
      return ((...args: unknown[]) => {
        const opts = extractCommandOpts(args) as { fix?: boolean };
        return doctorCommand({ fix: opts.fix === true }, globals);
      }) as CommandAction;
    }));

  program
    .command("repair")
    .description("Preview or execute a safe default-stream repair")
    .option("--preview", "preview the repair plan without opening a durable transaction")
    .option("--publish", "publish the repaired tip after verification")
    .action(lazyAction(async () => {
      const { registerRepair } = await import("../commands/repair.js");
      return ((...args: unknown[]) => {
        const opts = extractCommandOpts(args) as { preview?: boolean; publish?: boolean };
        return registerRepair(globals)(undefined, { preview: opts.preview === true, publish: opts.publish === true });
      }) as CommandAction;
    }));

  program
    .command("schema [path...]")
    .description("Emit the machine-readable command catalog")
    .option("--summary", "Return only version, command count, and command paths")
    .action(lazyAction(async () => {
      const { schemaCommand } = await import("../commands/schema.js");
      return ((pathArgs: unknown, opts: unknown) =>
        schemaCommand((pathArgs as string[] | undefined) ?? [], opts as { summary?: boolean }, VERSION, globals.host ?? productionHost)) as CommandAction;
    }));

  program
    .command("update")
    .description("Self-update: git pull, npm install, and rebuild sd")
    .action(lazyAction(async () => {
      const { updateCommand } = await import("../commands/update.js");
      return (() => updateCommand()) as CommandAction;
    }));

  program
    .command("config [op] [args...]")
    .description("Get, set, list, import, and manage repo-default soda configuration")
    .option("--profile", "use the user profile config (~/.sd/config.json)")
    .option("--user", "alias for --profile")
    .option("--workspace", "use the current workspace config (<repo>/.sd/config.json)")
    .option("--repo", "alias for --workspace")
    .option("--show-origin", "include the source scope and file for values")
    .option("--dry-run", "preview config repo-defaults apply without writing workspace config")
    .action(lazyAction(async () => {
      const { registerConfig } = await import("../commands/config.js");
      return registerConfig(globals) as CommandAction;
    }));

  program
    .command("journal [op]")
    .description("Inspect, export, or import the local journal operation history")
    .option("--limit <n>", "maximum operations for list/undoable/redoable (default: 50)")
    .option("--since <iso>", "filter records at or after an ISO timestamp")
    .option("--command <name>", "filter by command name")
    .option("--status <ok|error>", "filter by end status")
    .option("--output <file>", "export: write the journal archive")
    .option("--from <file>", "import: read the journal archive")
    .action(lazyAction(async () => {
      const { registerJournal } = await import("../commands/journal.js");
      return registerJournal(globals) as CommandAction;
    }));
 
  program
    .command("report [op] [zip]")
    .description("Inspect or export a compact report summary for the current workspace")
    .option("--event <id>", "filter the report to a specific event id")
    .option("--last-error", "include the last reported error in the result")
    .option("-o, --output <file>", "write the report output to a file")
    .action(lazyAction(async () => {
      const { registerReport } = await import("../commands/report.js");
      return ((...args: unknown[]) => {
        const opts = extractCommandOpts(args) as { event?: string; lastError?: boolean; output?: string };
        return registerReport(globals)(
          args[0] as string | undefined,
          args[1] as string | undefined,
          { event: opts.event, lastError: opts.lastError === true, output: opts.output },
        );
      }) as CommandAction;
    }));

  program
    .command("recovery [op]")
    .description("Inspect, export, or import soda recovery state")
    .option("-o, --output <file>", "export: output state archive path")
    .option("--from <file>", "import: input state archive path")
    .action(lazyAction(async () => {
      const { registerRecovery } = await import("../commands/recovery.js");
      return registerRecovery(globals) as CommandAction;
    }));

  await parseRouteProgram(program, remaining, globals);
}
