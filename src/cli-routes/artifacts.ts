// Route leanness invariant: never statically import from ../commands here. Load
// each command with a dynamic import inside lazyAction. See src/cli/route-runner.ts.
import type { Command } from "commander";
import type { SdGlobalOpts } from "../domain/types.js";
import { createRouteProgram, createRouteOption, parseRouteProgram, lazyAction, type CommandAction } from "../cli/route-runner.js";

export function buildRouteProgram(globals: SdGlobalOpts): Command {
  const program = createRouteProgram();

  program
    .command("materialize <path>")
    .description("Return base (HEAD) and changelist-owned post-image content for one file")
    .option("-c <cl>", "changelist that owns the file (default: default)")
    .action(lazyAction(async () => {
      const { registerMaterialize } = await import("../commands/materialize.js");
      return /* SAFETY: asserted as CommandAction. */ registerMaterialize(globals) as CommandAction;
    }));

  program
    .command("review [op] [target]")
    .description("Agent review control plane (list|show|inbox|note|navigate|claim|release|reply|resolve|abandon|mcp). Does not launch interactive UI.")
    .addOption(createRouteOption("-f <file>", "show: limit structure; note/navigate: file path", "file"))
    .addOption(createRouteOption("-p", "show: include patch bodies when available", "patch"))
    .addOption(createRouteOption("-s <id>", "session id when the target positional is a thread or task id", "session"))
    .addOption(createRouteOption("-t <state>", "inbox: filter active|resolved|abandoned|waiting|claimed|idle|replied", "state"))
    .addOption(createRouteOption("-m <text>", "note/release/reply/resolve message or reason", "message"))
    .addOption(createRouteOption("-r <rev>", "fail when session rev does not match", "ifMatch"))
    .addOption(createRouteOption("-a <name>", "note/navigate/claim/reply actor label", "actor"))
    .addOption(createRouteOption("-l <line>", "note/navigate: 1-based line (requires -f)", "line"))
    .addOption(createRouteOption("-k <hunkId>", "note/navigate: hunk id (requires -f)", "hunk"))
    .action(lazyAction(async () => {
      const { registerReview } = await import("../commands/review.js");
      return /* SAFETY: asserted as CommandAction. */ registerReview(globals) as CommandAction;
    }));

  program
    .command("vdiff [target]")
    .description("Open, serve, or write the standalone visual diff surface. Use `sd vdiff ...` for the commit-history pane.")
    .option("-c <commit>", "show a committed change as a read-only bundle")
    .option("-m <count>", "max submitted commits to list in the history pane (default 25)")
    .addOption(createRouteOption("-s <name>", "show the aggregate stream base-to-tip bundle as a read-only preview (. = current stream)", "stream"))
    .addOption(createRouteOption("-p <file>", "render captured sd diff JSON output", "fromDiff"))
    .addOption(createRouteOption("-i", "read captured sd diff JSON output from stdin", "stdin"))
    .addOption(createRouteOption("-o <file>", "write a self-contained HTML artifact and exit", "html"))
    .addOption(createRouteOption("-w", "serve the live visual diff without opening an app window", "noWindow"))
    .action(lazyAction(async () => {
      const { registerVdiff } = await import("../commands/vdiff.js");
      return /* SAFETY: asserted as CommandAction. */ registerVdiff(globals) as CommandAction;
    }));

  program
    .command("tdiff [target]")
    .description("Review a diff synchronously in the terminal.")
    .option("-c <commit>", "show a committed change as a read-only bundle")
    .option("-m <count>", "max submitted commits to list in history mode (default 25)")
    .addOption(createRouteOption("-s <name>", "show the aggregate stream base-to-tip bundle (. = current stream)", "stream"))
    .addOption(createRouteOption("-p <file>", "render captured sd diff JSON output", "fromDiff"))
    .addOption(createRouteOption("-i", "read captured sd diff JSON output from stdin", "stdin"))
    .action(lazyAction(async () => {
      const { registerTdiff } = await import("../commands/tdiff.js");
      return /* SAFETY: asserted as CommandAction. */ registerTdiff(globals) as CommandAction;
    }));

  program
    .command("pack [change]")
    .description("Pack a changelist into a portable .dpk archive (omitted change: non-empty default CL, else sole non-empty CL)")
    .option("-a", "pack all pending changelists into one archive without changing ownership")
    .option("-o <file>", "output .dpk path (default: <cl>.dpk)")
    .addOption(createRouteOption("-p <file>", "pack a captured sd diff JSON output", "fromDiff"))
    .addOption(createRouteOption("-i <file>", "inspect a .dpk archive", "inspect"))
    .addOption(createRouteOption("-v <file>", "verify a .dpk archive", "verify"))
    .action(lazyAction(async () => {
      const { registerPack } = await import("../commands/pack.js");
      return /* SAFETY: asserted as CommandAction. */ registerPack(globals) as CommandAction;
    }));

  program
    .command("apply <file>")
    .description("Apply a .dpk archive into a new pending changelist")
    .option("-f", "bypass base-revision mismatch and overwrite working files")
    .option("-c <cl>", "apply into existing/named pending CL (default: mint new)")
    .addOption(createRouteOption("-n", "preview the apply plan without changing the workspace", "dryRun"))
    .addOption(createRouteOption("-d <text>", "describe the planned apply actions; requires -n", "explain"))
    .action(lazyAction(async () => {
      const { registerApply } = await import("../commands/apply.js");
      return /* SAFETY: asserted as CommandAction. */ registerApply(globals) as CommandAction;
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
    await registerVdiff(globals)(historyMode ? VDIFF_HISTORY_TOKEN : undefined, { internalWorker: true, noWindow: remaining.includes("-w"), stream: optionValue(remaining, "-s"), m: optionValue(remaining, "-m") });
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
