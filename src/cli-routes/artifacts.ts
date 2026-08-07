// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import type { Command } from "commander";
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, parseRouteProgram, lazyAction, type CommandAction } from "../cli/route-runner.js";

export function buildRouteProgram(globals: SdGlobalOpts): Command {
  const program = createRouteProgram();

  program
    .command("materialize <path>")
    .description("Return base (HEAD) and changelist-owned post-image content for one file")
    .option("-c <cl>", "changelist that owns the file (default: default)")
    .action(lazyAction(async () => {
      const { registerMaterialize } = await import("../commands/materialize.js");
      return registerMaterialize(globals) as CommandAction;
    }));

  program
    .command("vdiff [target]")
    .description("Open, serve, or write the standalone visual diff surface. Use `sd vdiff ...` for the commit-history pane.")
    .option("-c <commit>", "show a committed change as a read-only bundle")
    .option("-m <count>", "max submitted commits to list in the history pane (default 25)")
    .option("--stream <name>", "show the aggregate stream base-to-tip bundle as a read-only preview (. = current stream)")
    .option("--from-diff <file>", "render captured sd diff JSON output")
    .option("--stdin", "read captured sd diff JSON output from stdin")
    .option("--html <file>", "write a self-contained HTML artifact and exit")
    .option("--no-window", "serve the live visual diff without opening an app window")
    .action(lazyAction(async () => {
      const { registerVdiff } = await import("../commands/vdiff.js");
      return registerVdiff(globals) as CommandAction;
    }));

  program
    .command("tdiff [target]")
    .description("Review a diff synchronously in the terminal.")
    .option("-c <commit>", "show a committed change as a read-only bundle")
    .option("-m <count>", "max submitted commits to list in history mode (default 25)")
    .option("--stream <name>", "show the aggregate stream base-to-tip bundle (. = current stream)")
    .option("--from-diff <file>", "render captured sd diff JSON output")
    .option("--stdin", "read captured sd diff JSON output from stdin")
    .action(lazyAction(async () => {
      const { registerTdiff } = await import("../commands/tdiff.js");
      return registerTdiff(globals) as CommandAction;
    }));

  program
    .command("pack [change]")
    .description("Pack a changelist into a portable .dpk archive")
    .option("-o <file>", "output .dpk path (default: <cl>.dpk)")
    .option("--from-diff <file>", "pack a captured sd diff JSON output")
    .option("--inspect <file>", "inspect a .dpk archive")
    .option("--verify <file>", "verify a .dpk archive")
    .action(lazyAction(async () => {
      const { registerPack } = await import("../commands/pack.js");
      return registerPack(globals) as CommandAction;
    }));

  program
    .command("apply <file>")
    .description("Apply a .dpk archive into a new pending changelist")
    .option("-f", "bypass base-revision mismatch and overwrite working files")
    .option("-c <cl>", "apply into existing/named pending CL (default: mint new)")
    .option("--dry-run", "preview the apply plan without changing the workspace")
    .option("--explain", "describe the planned apply actions; requires --dry-run")
    .action(lazyAction(async () => {
      const { registerApply } = await import("../commands/apply.js");
      return registerApply(globals) as CommandAction;
    }));

  return program;
}

export async function runCliRoute(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  if (remaining[0] === "vdiff" && remaining.includes("--__vdiff-worker")) {
    const { registerVdiff, VDIFF_HISTORY_TOKEN } = await import("../commands/vdiff.js");
    // The `...` alias enables the history pane. The worker re-entry carries that
    // choice through a marker flag, so plain `sd vdiff` stays two-pane while
    // `sd vdiff ...` restores the commit-history pane after re-entry. -m carries
    // any non-default depth.
    const historyMode = remaining.includes("--__vdiff-history");
    await registerVdiff(globals)(historyMode ? VDIFF_HISTORY_TOKEN : undefined, { internalWorker: true, noWindow: remaining.includes("--no-window"), stream: optionValue(remaining, "--stream"), m: optionValue(remaining, "-m") });
    return;
  }

  const program = buildRouteProgram(globals);
  await parseRouteProgram(program, remaining, globals);
}

function optionValue(args: string[], name: string): string | undefined {
  const index = args.indexOf(name);
  if (index < 0) {
    return undefined;
  }
  const value = args[index + 1];
  return value && !value.startsWith("-") ? value : undefined;
}
