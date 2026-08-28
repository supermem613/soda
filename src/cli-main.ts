import { Command } from "commander";
import type { SdGlobalOpts } from "./domain/types.js";
import { formatRawError, type StructuredErrorEnvelopeDetails } from "./formatters/index.js";
import { formatTopLevelHelp, renderCommandHelp, type HelpOutputForm } from "./cli/help-format.js";
import { productionHost, ExitSignal } from "./platform/host.js";
import { applyExitOverride, createRouteOption, type CommandAction } from "./cli/route-runner.js";
import { moduleDir, readSodaVersion } from "./platform/installRoot.js";
import type { JsonObject } from "./domain/json.js";
import { isObjectOrNull, isRuntimeFunction, isRuntimeNumber, isRuntimeString } from "./domain/runtime-type.js";

const VERSION = readSodaVersion(moduleDir(import.meta.url));

type CommanderAction = Parameters<Command["action"]>[0];

function resolveHelpOutput(globals: SdGlobalOpts): HelpOutputForm {
  const host = /* SAFETY: asserted as { isTTY?: boolean; columns?: number } | undefined. */ globals.host as { isTTY?: boolean; columns?: number } | undefined;
  return {
    columns: host?.columns ?? process.stderr.columns,
    isTTY: host?.isTTY ?? process.stderr.isTTY === true,
  };
}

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

function lazyAction(load: () => Promise<CommandAction>): CommanderAction {
  return async function (this: Command, ...args: unknown[]) {
    const action = await load();
    await action.apply(this, args);
  };
}

function isHelpRequest(args: readonly string[]): boolean {
  for (const arg of args) {
    if (arg === "--") {
      return false;
    }
    if (arg === "help" || arg === "-h") {
      return true;
    }
  }
  return false;
}

function resolveMainCommandName(remaining: readonly string[]): string | undefined {
  for (const arg of remaining) {
    if (arg === "--") {
      break;
    }
    if (arg.startsWith("-")) {
      continue;
    }
    return arg;
  }
  return undefined;
}

function extractMissingParameter(message: string): string | undefined {
  const match = message.match(/missing (?:required )?(?:argument|option) ['"]?([^'"]+)['"]?/i);
  return match?.[1];
}

function buildUsageErrorDetails(remaining: readonly string[], message: string): StructuredErrorEnvelopeDetails {
  const details: StructuredErrorEnvelopeDetails = {};
  const missingParameter = extractMissingParameter(message);
  if (missingParameter) {
    details.missingParameter = missingParameter;
  }
  const commandName = resolveMainCommandName(remaining);
  if (commandName) {
    details.schema = `sd schema ${commandName}`;
  }
  return details;
}

function isVersionRequest(args: readonly string[]): boolean {
  return args.includes("-V");
}

export function buildProgram(globals: SdGlobalOpts): Command {
  const program = new Command();

  // Keep per-command help stable across TTY, piped, and CI invocations. The
  // top-level help screen has its own adaptive formatter below.
  program.configureHelp({ helpWidth: 80 });

  program
    .name("sd")
    .description("Agent-first version control for ordinary git repos")
    .helpOption("-h")
    .version(VERSION, "-V");

  const dev = new Command("dev");
  dev.description("Developer-only commands");

  const gitInterlock = new Command("git-interlock");
  gitInterlock.description("Manage the local git interlock bypass marker");

  gitInterlock
    .command("disable")
    .description("Disable raw git interlock hooks locally for this repo")
    .addOption(createRouteOption("-d <reason>", "reason for the bypass", "reason"))
    .action(lazyAction(async () => {
      const { devCommand } = await import("./commands/dev.js");
      return (...args: unknown[]) => {
        type AssertionContract = { reason?: string };
const opts = /* SAFETY: asserted as AssertionContract. */ extractCommandOpts(args) as AssertionContract;
        return devCommand({ kind: "git-interlock", action: "disable", reason: opts.reason }, globals);
      };
    }));

  gitInterlock
    .command("enable")
    .description("Enable raw git interlock hooks for this repo")
    .action(lazyAction(async () => {
      const { devCommand } = await import("./commands/dev.js");
      return () => devCommand({ kind: "git-interlock", action: "enable" }, globals);
    }));

  gitInterlock
    .command("status")
    .description("Report the local git interlock bypass state")
    .action(lazyAction(async () => {
      const { devCommand } = await import("./commands/dev.js");
      return () => devCommand({ kind: "git-interlock", action: "status" }, globals);
    }));

  const perf = new Command("perf");
  perf.description("Manage the sd performance-breakdown toggle");
  perf
    .command("on")
    .description("Enable perf breakdown capture for every sd command in this repo")
    .action(lazyAction(async () => {
      const { devCommand } = await import("./commands/dev.js");
      return () => devCommand({ kind: "perf", action: "on" }, globals);
    }));
  perf
    .command("off")
    .description("Disable perf breakdown capture in this repo")
    .action(lazyAction(async () => {
      const { devCommand } = await import("./commands/dev.js");
      return () => devCommand({ kind: "perf", action: "off" }, globals);
    }));
  perf
    .command("status")
    .description("Report whether perf breakdown capture is enabled")
    .action(lazyAction(async () => {
      const { devCommand } = await import("./commands/dev.js");
      return () => devCommand({ kind: "perf", action: "status" }, globals);
    }));

  dev.addCommand(gitInterlock);
  dev.addCommand(perf);
  program.addCommand(dev);

  const hooks = new Command("hooks");
  hooks.description("Manage sd-managed git hooks integration");

  hooks
    .command("integrate")
    .description("Preview or install managed git hooks integration")
    .addOption(createRouteOption("-n", "Report current and managed hooks routing without mutating core.hooksPath", "preview"))
    .addOption(createRouteOption("-y", "Install managed hooks and adopt the prior core.hooksPath", "yes"))
    .addOption(createRouteOption("-r", "Restore the captured prior core.hooksPath", "rollback"))
    .action(lazyAction(async () => {
      const { registerHooksIntegrate } = await import("./commands/hooks.js");
      return (...args: unknown[]) => {
        type AssertionContract2 = { preview?: boolean; yes?: boolean; rollback?: boolean };
const opts = /* SAFETY: asserted as AssertionContract2. */ extractCommandOpts(args) as AssertionContract2;
        return registerHooksIntegrate(globals)({ preview: opts.preview === true, yes: opts.yes === true, rollback: opts.rollback === true });
      };
    }));

  hooks
    .command("status")
    .description("Report the current git hooks integration state")
    .action(lazyAction(async () => {
      const { registerHooksStatus } = await import("./commands/hooks.js");
      return registerHooksStatus(globals);
    }));

  program.addCommand(hooks);

  const doctor = new Command("doctor");
  doctor.description("Health check: verify environment and configuration");

  program.addCommand(doctor);

  program
    .command("schema [path...]")
    .description("Emit the machine-readable command catalog");

  const updateCmd = program
    .command("update")
    .description("Self-update: git pull, npm install, and rebuild sd");
  updateCmd.helpInformation = () => renderCommandHelp("update", resolveHelpOutput(globals));

  // Opened-files surface. Files are opened automatically by auto-discovery
  // (any working-tree change is sunk into the default changelist); there are no
  // mark-for-edit verbs. Use `assign -c <cl>` to move opened files into a named
  // changelist.
  program
    .command("opened [path]")
    .description("List opened files grouped by pending changelist; pass a path to scope to one subtree");
  program
    .command("revert [files...]")
    .description("Discard pending changes for file(s)");
  program
    .command("assign <files...>")
    .description("Move opened files between pending changelists");
  program
    .command("chunk <spec>")
    .description("Assign changed lines of a file to a changelist (file:start-end)");
  program
    .command("chunks [file]")
    .description("List the per-chunk ownership of opened text files");
  program
    .command("conflicts")
    .description("List carried conflicts recorded by a stream pull");
  program
    .command("resolve <file>")
    .description("Clear a carried conflict after reconciling the file");
  program
    .command("continue")
    .description("Continue the active conflict transaction after resolution");
  program
    .command("abort")
    .description("Abort the active conflict transaction");
  program
    .command("merge [stream]")
    .description("Merge a local stream into the current stream, or abort / continue an in-flight merge");
  program
    .command("stream")
    .description("List streams, or manage them with create/switch/delete/compact");
  program
    .command("diff [files...]")
    .description("Diff opened files against have-revision");
  program
    .command("vdiff [target]")
    .description("Open, serve, or write the standalone visual diff surface.");
  program
    .command("review [op] [target]")
    .description("Agent review control plane without launching UI.");
  program
    .command("tdiff [target]")
    .description("Review a diff synchronously in the terminal")
    .option("-c <commit>", "show a committed change as a read-only bundle")
    .option("-m <count>", "max submitted commits to list in history mode (default 25)")
    .addOption(createRouteOption("-s <name>", "show the aggregate stream base-to-tip bundle as a read-only preview (. = current stream)", "stream"))
    .addOption(createRouteOption("-p <file>", "render captured sd diff JSON output", "fromDiff"))
    .addOption(createRouteOption("-i", "read captured sd diff JSON output from stdin", "stdin"))
    .action(lazyAction(async () => {
      const { registerTdiff } = await import("./commands/tdiff.js");
      return /* SAFETY: asserted as CommandAction. */ registerTdiff(globals) as CommandAction;
    }));
  program
    .command("submit")
    .description("Submit a pending changelist as a git commit");
  program
    .command("reword [commit-ish]")
    .description("Reword a pending changelist description or rewrite the current HEAD commit");
  program
    .command("undo <eventId>")
    .description("Undo a specific undoable sd operation in this workspace by event ID");
  program
    .command("redo <eventId>")
    .description("Redo a specific operation undone by sd undo by event ID");
  program
    .command("init [path]")
    .description("Initialize a git repository in the target directory");
  program
    .command("uninit")
    .description("Remove soda-managed git interlock state and the repo workspace");
  program
    .command("connect <remote> [path]")
    .description("Connect an existing repository to a local or bare remote");
  program
    .command("clone <remote> [path]")
    .description("Clone a local or bare remote into a new working repository");
  program
    .command("pull [branch]")
    .description("Reconcile inbound: the current branch, or adopt/integrate a remote branch into the current stream");
  program
    .command("push [branch]")
    .description("Publish the current branch, or publish/bind the current stream to a remote branch");
  program
    .command("clean")
    .description("Remove untracked files from the working tree (recovery snapshot written first)");

  // Git-wrapper daily loop. These let sd be a full git wrapper for routine
  // navigation so you never drop to raw `git`. Raw `git` stays available as the
  // explicit bypass for advanced operations (merge/rebase/cherry-pick/remote).
  const statusCmd = program
    .command("status")
    .description("Fast local snapshot: branch, changelists, opened files, conflicts, and freshness tokens");
  statusCmd.helpInformation = () => renderCommandHelp("status", resolveHelpOutput(globals));
  program
    .command("config [op] [args...]")
    .description("Get, set, list, import, and manage repo-default soda configuration");
  program
    .command("journal [op]")
    .description("Inspect, export, or import the local journal operation history");

  program
    .command("report [op] [zip]")
    .description("Create or inspect a diagnostic report bundle");
  // Workspace / metadata surface.
  program
    .command("sync")
    .description("Reconcile inbound and publish the current branch (pull + push)");
  program
    .command("rewind <path@rev>")
    .description("Rewind a single file to a past revision (HEAD unmoved)");
  program
    .command("change [cl]")
    .description("Create, delete, or protect/unprotect a named pending changelist");
  program
    .command("files <pattern...>")
    .description("List files in the depot matching pattern(s)");
  program
    .command("print <files...>")
    .description("Print contents of file(s) at a given revision (#have by default)");
  program
    .command("materialize <path>")
    .description("Return base (HEAD) and changelist-owned post-image content for one file");
  program
    .command("describe <cls...>")
    .description("Describe one or more changelists (submitted = commit)");
  program
    .command("annotate <path>")
    .description("Per-line blame for a file (path@rev for a specific revision)");
  program
    .command("history")
    .description("Consolidated code history: your streams and a bounded submitted tail");
  program
    .command("filelog <files...>")
    .description("Show revision history for file(s)");
  const shelf = program
    .command("shelf")
    .description("Manage shelf archives for pending changelists");
  shelf
    .command("save <cl>")
    .description("Save the opened files in a pending changelist as a shelf")
    .action(lazyAction(async () => {
      const { registerShelveSave } = await import("./commands/shelve.js");
      return /* SAFETY: asserted as CommandAction. */ registerShelveSave(globals) as CommandAction;
    }));
  shelf
    .command("list")
    .description("List existing shelves")
    .action(lazyAction(async () => {
      const { registerShelveList } = await import("./commands/shelve.js");
      return /* SAFETY: asserted as CommandAction. */ registerShelveList(globals) as CommandAction;
    }));
  shelf
    .command("show <id>")
    .description("Show the files in a shelf")
    .action(lazyAction(async () => {
      const { registerShelveShow } = await import("./commands/shelve.js");
      return /* SAFETY: asserted as CommandAction. */ registerShelveShow(globals) as CommandAction;
    }));
  shelf
    .command("restore <id>")
    .description("Restore a shelf into a pending changelist")
    .option("-c <cl>", "target changelist (default: default)")
    .option("-k", "keep the shelf after restoring instead of consuming it")
    .option("-f", "take shelved WIP whole-file instead of 3-way merging onto current HEAD")
    .addOption(createRouteOption("-n", "preview the restore merge plan without changing the workspace", "dryRun"))
    .addOption(createRouteOption("-d <text>", "describe the planned restore actions; requires -n", "explain"))
    .action(lazyAction(async () => {
      const { registerShelfRestore } = await import("./commands/shelfRestore.js");
      return /* SAFETY: asserted as CommandAction. */ registerShelfRestore(globals) as CommandAction;
    }));
  shelf
    .command("delete <id>")
    .description("Delete a shelf")
    .action(lazyAction(async () => {
      const { registerShelveDelete } = await import("./commands/shelve.js");
      return /* SAFETY: asserted as CommandAction. */ registerShelveDelete(globals) as CommandAction;
    }));
  program.command("help [topic]").description("Show help for a command or topic").action(lazyAction(async () => {
    const { registerHelp } = await import("./commands/help.js");
    return /* SAFETY: asserted as CommandAction. */ registerHelp(globals, program) as CommandAction;
  }));
  program
    .command("label <name>")
    .description("Create, annotate, or delete a label (git tag)");
  program
    .command("labels [pattern]")
    .description("List labels (git tags) matching optional substring pattern");

  program
    .command("pack [change]")
    .description("Pack a changelist into a portable .dpk archive");

  program
    .command("apply <file>")
    .description("Apply a .dpk archive into a new pending changelist");

  program
    .command("recovery [op]")
    .description("Inspect, export, import, or repair soda recovery state");

  program
    .command("repair")
    .description("Preview or execute a safe default-stream repair transaction");

  const sidequestCmd = program
    .command("sidequest [op] [name]")
    .description("Manage sidequests (disposable local worktrees bound to a stream). Run `sd sidequest` for the subcommand list.");
  sidequestCmd.helpInformation = () => renderCommandHelp("sidequest", resolveHelpOutput(globals));

  program.helpInformation = () => formatTopLevelHelp(program);

  return program;
}

export async function runMainCli(globals: SdGlobalOpts, remaining: string[]): Promise<void> {
  const host = globals.host ?? productionHost;
  const program = buildProgram(globals);

  if (isVersionRequest(remaining)) {
    host.out(`sd v${VERSION}\n`);
    host.exit(0);
  }

  if (remaining.length === 0) {
  // Bare `sd` with no command prints the usage screen, which is the documented
  // text exemption (same class as `--help`). It exits non-zero because SD treats
  // a command-less invocation as an error, with the usage as the "what next".
    host.err(`sd v${VERSION} (soda)\n\n`);
    host.err(program.helpInformation());
    host.exit(1);
  }

  // soda is JSON-only. Help and version are the text-exempt usage screens. Help
  // goes to stderr so stdout wrappers and agents never intercept it as command
  // data; version remains stdout. Every other parser failure (unknown option
  // such as a removed `--text` / `-ztag`, missing argument, unknown command) must
  // surface as the standard JSON error envelope, not commander's human text.
  const helpRequest = isHelpRequest(remaining);
  const TEXT_EXEMPT_CODES = new Set([
    "commander.help",
    "commander.helpDisplayed",
    "commander.version",
  ]);
  const jsonOutput = {
    writeOut: (str: string) => helpRequest ? host.err(str) : host.out(str),
    // Suppress commander's human error text; the catch below emits JSON instead.
    writeErr: () => {},
  };
  // exitOverride / configureOutput are per-command and are NOT inherited by
  // subcommands, so apply them across the whole command tree. Otherwise a parse
  // error on a command or nested subcommand from a removed format flag would
  // exit silently instead of surfacing the JSON error envelope.
  applyExitOverride(program, jsonOutput);

  // Splice the cleaned argv back together (node + script + remaining).
  await program.parseAsync(["node", "sd", ...remaining]).catch((err) => {
    if (err instanceof ExitSignal) {
      throw err;
    }
    type AssertionContract3 = { code?: string; exitCode?: number; message?: string };
const e = /* SAFETY: asserted as AssertionContract3. */ err as AssertionContract3;
    const isCommanderError = isRuntimeString(e.code) && e.code.startsWith("commander.");
    if (isCommanderError && TEXT_EXEMPT_CODES.has(e.code!)) {
    // Help / version text was already written by commander.
      host.exit(e.exitCode ?? 0);
    }
    if (isCommanderError) {
      const message = (e.message ?? String(err)).replace(/^error:\s*/i, "").trim();
      host.out(
        formatRawError(
          resolveMainCommandName(remaining) ?? "sd",
          `soda: ${message}`,
          "Run 'sd help' for usage.",
          buildUsageErrorDetails(remaining, message),
        ),
      );
      host.exit(isRuntimeNumber(e.exitCode) && e.exitCode !== 0 ? e.exitCode : 1);
    }
    // A non-commander rejection is a genuine internal failure, not a usage error.
    // Mirror runtime.ts: report it as an internal error on stderr, exit 2.
    const msg = err instanceof Error ? err.message : String(err);
    host.err(`soda: internal error: ${msg}\n`);
    host.exit(2);
  });
}
