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

  const doctor = program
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

  doctor
    .command("streams")
    .description("Diagnose stream identity and binding drift")
    .option("--fix", "repair stream bindings and schema drift")
    .action(lazyAction(async () => {
      const { doctorStreamsCommand } = await import("../commands/doctor.js");
      return ((...args: unknown[]) => {
        const opts = extractCommandOpts(args) as { fix?: boolean };
        return doctorStreamsCommand({ fix: opts.fix === true }, globals);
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
    .description("Get, set, list, and import soda configuration")
    .option("--profile", "use the user profile config (~/.sd/config.json)")
    .option("--user", "alias for --profile")
    .option("--workspace", "use the current workspace config (<repo>/.sd/config.json)")
    .option("--repo", "alias for --workspace")
    .option("--show-origin", "include the source scope and file for values")
    .action(lazyAction(async () => {
      const { registerConfig } = await import("../commands/config.js");
      return registerConfig(globals) as CommandAction;
    }));

  program
    .command("blackbox [op]")
    .description("Inspect the local-only command event log")
    .option("--limit <n>", "maximum records for show (default: 50)")
    .option("--worktree <name>", "query: filter by worktree name")
    .option("--stream <name>", "query: filter by stream name")
    .option("--sidequest <name>", "query: filter by sidequest name")
    .option("--command <name>", "query: filter by command name")
    .option("--event-id <id>", "query: filter by blackbox event id")
    .option("--since <iso>", "query: filter records at or after an ISO timestamp")
    .option("--status <ok|error>", "query: filter by end status")
    .option("--output <file>", "export: write a forensic blackbox archive")
    .option("--from <file>", "import: read a forensic blackbox archive")
    .action(lazyAction(async () => {
      const { registerBlackbox } = await import("../commands/blackbox.js");
      return registerBlackbox(globals) as CommandAction;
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
