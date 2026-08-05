import { Command, Option } from "commander";
import type { SdGlobalOpts } from "./domain/types.js";
import { formatRawError, type StructuredErrorEnvelopeDetails } from "./formatters/index.js";
import { formatTopLevelHelp, renderCommandHelp, type HelpOutputShape } from "./cli/help-format.js";
import { productionHost, ExitSignal } from "./platform/host.js";
import { applyExitOverride } from "./cli/route-runner.js";
import { moduleDir, readSodaVersion } from "./platform/installRoot.js";

const VERSION = readSodaVersion(moduleDir(import.meta.url));

type CommandAction = (...args: unknown[]) => unknown;
type CommanderAction = Parameters<Command["action"]>[0];

function resolveHelpOutput(globals: SdGlobalOpts): HelpOutputShape {
  const host = globals.host as { isTTY?: boolean; columns?: number } | undefined;
  return {
    columns: host?.columns ?? process.stderr.columns,
    isTTY: host?.isTTY ?? process.stderr.isTTY === true,
  };
}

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

function lazyAction(load: () => Promise<CommandAction>): CommanderAction {
  return async (...args: unknown[]) => {
    const action = await load();
    await action(...args);
  };
}

function isHelpRequest(args: readonly string[]): boolean {
  for (const arg of args) {
    if (arg === "--") {
      return false;
    }
    if (arg === "help" || arg === "--help" || arg === "-h") {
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
  return args.includes("--version") || args.includes("-V");
}

function createNoHooksOption(): Option {
  const option = new Option("--no-hooks", "skip lifecycle hooks for this command");
  option.negate = false;
  option.defaultValue = false;
  option.attributeName = () => "noHooks";
  Object.defineProperty(option, "isBoolean", { value: () => true });
  return option;
}

export function buildProgram(globals: SdGlobalOpts): Command {
  const program = new Command();

  // Keep per-command help stable across TTY, piped, and CI invocations. The
  // top-level help screen has its own adaptive formatter below.
  program.configureHelp({ helpWidth: 80 });

  program
    .name("sd")
    .description("Agent-first version control for ordinary git repos")
    .version(VERSION);

  const dev = new Command("dev");
  dev.description("Developer-only commands");

  const gitInterlock = new Command("git-interlock");
  gitInterlock.description("Manage the local git interlock bypass marker");

  gitInterlock
    .command("disable")
    .description("Disable raw git interlock hooks locally for this repo")
    .requiredOption("--reason <reason>", "reason for the bypass")
    .action(lazyAction(async () => {
      const { devCommand } = await import("./commands/dev.js");
      return (...args: unknown[]) => {
        const opts = extractCommandOpts(args) as { reason?: string };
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
    .option("--preview", "Report current and managed hooks routing without mutating core.hooksPath")
    .option("--yes", "Install managed hooks and adopt the prior core.hooksPath")
    .option("--rollback", "Restore the captured prior core.hooksPath")
    .action(lazyAction(async () => {
      const { registerHooksIntegrate } = await import("./commands/hooks.js");
      return (...args: unknown[]) => {
        const opts = extractCommandOpts(args) as { preview?: boolean; yes?: boolean; rollback?: boolean };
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
  doctor
    .description("Health check: verify environment and configuration")
    .option("--fix", "reclaim stray sidequest worktree dirs not backed by a live sidequest")
    .action(lazyAction(async () => {
      const { doctorCommand } = await import("./commands/doctor.js");
      return (...args: unknown[]) => {
        const opts = extractCommandOpts(args) as { fix?: boolean };
        return doctorCommand({ fix: opts.fix === true }, globals);
      };
    }));

  program.addCommand(doctor);

  program
    .command("schema [path...]")
    .description("Emit the machine-readable command catalog")
    .option("--summary", "Return only version, command count, and command paths")
    .action(lazyAction(async () => {
      const { schemaCommand } = await import("./commands/schema.js");
      return ((pathArgs: unknown, opts: unknown) =>
        schemaCommand((pathArgs as string[] | undefined) ?? [], opts as { summary?: boolean }, VERSION, globals.host ?? productionHost)) as CommandAction;
    }));

  const updateCmd = program
    .command("update")
    .description("Self-update: git pull, npm install, and rebuild sd")
    .action(lazyAction(async () => {
      const { updateCommand } = await import("./commands/update.js");
      return () => updateCommand();
    }));
  updateCmd.helpInformation = () => renderCommandHelp("update", resolveHelpOutput(globals));

  // Opened-files surface. Files are opened automatically by auto-discovery
  // (any working-tree change is sunk into the default changelist); there are no
  // mark-for-edit verbs. Use `assign -c <cl>` to move opened files into a named
  // changelist.
  program
    .command("opened [path]")
    .description("List opened files grouped by pending changelist; pass a path to scope to one subtree")
    .option("-c <cl>", "filter by changelist")
    .option("-a", "list all changelists")
    .action(lazyAction(async () => {
      const { registerOpened } = await import("./commands/opened.js");
      return registerOpened(globals) as CommandAction;
    }));
  program
    .command("revert [files...]")
    .description("Discard pending changes for file(s)")
    .option("-c <cl>", "filter by changelist")
    .option("-a", "revert all opened files (use with -c to limit to one CL)")
    .action(lazyAction(async () => {
      const { registerRevert } = await import("./commands/revert.js");
      return registerRevert(globals) as CommandAction;
    }));
  program
    .command("assign <files...>")
    .description("Move opened files between pending changelists")
    .option("-c <cl>", "target changelist")
    .option("-d <description>", "set/update the target changelist description when files are assigned")
    .action(lazyAction(async () => {
      const { registerAssign } = await import("./commands/assign.js");
      return registerAssign(globals) as CommandAction;
    }));
  program
    .command("chunk <spec>")
    .description("Assign changed lines of a file to a changelist (file:start-end)")
    .option("-c <cl>", "target changelist")
    .option("-d", "unassign the chunk(s) back to default")
    .action(lazyAction(async () => {
      const { registerChunk } = await import("./commands/chunk.js");
      return registerChunk(globals) as CommandAction;
    }));
  program
    .command("chunks [file]")
    .description("List the per-chunk ownership of opened text files")
    .action(lazyAction(async () => {
      const { registerChunks } = await import("./commands/chunks.js");
      return registerChunks(globals) as CommandAction;
    }));
  program
    .command("conflicts")
    .description("List carried conflicts recorded by a stream pull")
    .option("--chunks", "List one record per conflict chunk (the per-chunk view)")
    .action(lazyAction(async () => {
      const { registerConflicts } = await import("./commands/conflicts.js");
      return registerConflicts(globals) as CommandAction;
    }));
  program
    .command("resolve <file>")
    .description("Clear a carried conflict after reconciling the file")
    .option("--accept <ref>", "accept one side of the conflict by ref (a stream, origin/<branch>, or 'base')")
    .option("--chunk <id>", "accept just one conflict chunk by id (from 'sd conflicts --chunks'); requires --accept")
    .option("--current", "accept the current side of the conflict")
    .option("--incoming", "accept the incoming side of the conflict")
    .option("--base", "accept the base side of the conflict")
    .action(lazyAction(async () => {
      const { registerResolve } = await import("./commands/resolve.js");
      return registerResolve(globals) as CommandAction;
    }));
  program
    .command("continue")
    .description("Continue the active conflict transaction after resolution")
    .action(lazyAction(async () => {
      const { registerContinue } = await import("./commands/continue.js");
      return registerContinue(globals) as CommandAction;
    }));
  program
    .command("abort")
    .description("Abort the active conflict transaction")
    .action(lazyAction(async () => {
      const { registerAbort } = await import("./commands/abort.js");
      return registerAbort(globals) as CommandAction;
    }));
  program
    .command("merge [stream]")
    .description("Merge a local stream into the current stream, or --abort / --continue an in-flight merge")
    .option("-f", "force the merge even with opened files")
    .option("--abort", "abort an in-flight merge and restore the pre-merge state")
    .option("--continue", "finalize an in-flight merge once its conflicts are resolved")
    .action(lazyAction(async () => {
      const { registerMerge } = await import("./commands/merge.js");
      return registerMerge(globals) as CommandAction;
    }));
  program
    .command("stream [name]")
    .description("List streams, or create/switch to a named stream (hidden line of work)")
    .option("-d", "delete the named stream")
    .addOption(createNoHooksOption())
    .action(lazyAction(async () => {
      const { registerStream } = await import("./commands/stream.js");
      return registerStream(globals) as CommandAction;
    }));
  program
    .command("diff [files...]")
    .description("Diff opened files against have-revision")
    .option("-c <cl>", "filter by pending changelist or committed change")
    .option("--stream <name>", "show the aggregate stream base-to-tip bundle as a read-only preview (. = current stream)")
    .option("--from <rev>", "diff the committed range from this revision (read-only)")
    .option("--to <rev>", "end revision for --from range diff (default: HEAD)")
    .option("--from-dpk <file>", "diff the contents of a DPK pack (read-only)")
    .action(lazyAction(async () => {
      const { registerDiff } = await import("./commands/diff.js");
      return registerDiff(globals) as CommandAction;
    }));
  program
    .command("vdiff [target]")
    .description("Open, serve, or write the standalone visual diff surface.")
    .option("-c <commit>", "show a committed change as a read-only bundle")
    .option("--stream <name>", "show the aggregate stream base-to-tip bundle as a read-only preview (. = current stream)")
    .option("--from-diff <file>", "render captured sd diff JSON output")
    .option("--stdin", "read captured sd diff JSON output from stdin")
    .option("--html <file>", "write a self-contained HTML artifact and exit")
    .action(lazyAction(async () => {
      const { registerVdiff } = await import("./commands/vdiff.js");
      return registerVdiff(globals) as CommandAction;
    }));
  program
    .command("tdiff [target]")
    .description("Review a diff synchronously in the terminal")
    .option("-c <commit>", "show a committed change as a read-only bundle")
    .option("-m <count>", "max submitted commits to list in history mode (default 25)")
    .option("--stream <name>", "show the aggregate stream base-to-tip bundle as a read-only preview (. = current stream)")
    .option("--from-diff <file>", "render captured sd diff JSON output")
    .option("--stdin", "read captured sd diff JSON output from stdin")
    .action(lazyAction(async () => {
      const { registerTdiff } = await import("./commands/tdiff.js");
      return registerTdiff(globals) as CommandAction;
    }));
  program
    .command("submit")
    .description("Submit a pending changelist as a git commit")
    .option("-c <cl>", "changelist to submit (default: 'default')")
    .option("-d <description>", "override changelist description")
    .action(lazyAction(async () => {
      const { registerSubmit } = await import("./commands/submit.js");
      return registerSubmit(globals) as CommandAction;
    }));
  program
    .command("reword [commit-ish]")
    .description("Reword a pending changelist description or rewrite the current HEAD commit")
    .option("-c, --change <cl>", "reword a pending changelist instead of a commit")
    .option("-d, --description <description>", "new description")
    .action(lazyAction(async () => {
      const { registerReword } = await import("./commands/reword.js");
      return registerReword(globals) as CommandAction;
    }));
  program
    .command("undo <eventId>")
    .description("Undo a specific undoable sd operation in this workspace by event ID")
    .option("--dry-run", "preview the targeted undo event without restoring state")
    .action(lazyAction(async () => {
      const { registerUndo } = await import("./commands/undoRedo.js");
      return registerUndo(globals) as CommandAction;
    }));
  program
    .command("redo <eventId>")
    .description("Redo a specific operation undone by sd undo by event ID")
    .option("--dry-run", "preview the targeted redo event without restoring state")
    .action(lazyAction(async () => {
      const { registerRedo } = await import("./commands/undoRedo.js");
      return registerRedo(globals) as CommandAction;
    }));
  program
    .command("init [path]")
    .description("Initialize a git repository in the target directory")
    .action(lazyAction(async () => {
      const { registerInit } = await import("./commands/init.js");
      return registerInit(globals) as CommandAction;
    }));
  program
    .command("uninit")
    .description("Remove soda-managed git interlock state and the repo workspace")
    .action(lazyAction(async () => {
      const { registerUninit } = await import("./commands/uninit.js");
      return registerUninit(globals) as CommandAction;
    }));
  program
    .command("connect <remote> [path]")
    .description("Connect an existing repository to a local or bare remote")
    .action(lazyAction(async () => {
      const { registerConnect } = await import("./commands/connect.js");
      return registerConnect(globals) as CommandAction;
    }));
  program
    .command("clone <remote> [path]")
    .description("Clone a local or bare remote into a new working repository")
    .action(lazyAction(async () => {
      const { registerClone } = await import("./commands/clone.js");
      return registerClone(globals) as CommandAction;
    }));
  program
    .command("pull [branch]")
    .description("Reconcile inbound: the current branch, or adopt/integrate a remote branch into the current stream")
    .option("-r <remote>", "remote to reconcile against (default: 'origin')")
    .option("-n", "preview without applying")
    .option("-f", "force overwrite of local changes")
    .option("--fetch-only", "fetch remote-tracking refs only; leave HEAD and the working tree unchanged")
    .addOption(createNoHooksOption())
    .action(lazyAction(async () => {
      const { registerPull } = await import("./commands/pull.js");
      return registerPull(globals) as CommandAction;
    }));
  program
    .command("push [branch]")
    .description("Publish the current branch, or publish/bind the current stream to a remote branch")
    .option("-r <remote>", "remote to publish to (default: 'origin')")
    .option("-n", "preview without pushing")
    .option("--target <branch>", "explicit integration target branch for a named stream")
    .action(lazyAction(async () => {
      const { registerPush } = await import("./commands/push.js");
      return registerPush(globals) as CommandAction;
    }));
  program
    .command("clean")
    .description("Remove untracked files from the working tree (recovery snapshot written first)")
    .option("-n", "preview the files that would be removed; delete nothing")
    .option("-x", "also remove ignored files")
    .action(lazyAction(async () => {
      const { registerClean } = await import("./commands/clean.js");
      return registerClean(globals) as CommandAction;
    }));

  // Git-wrapper daily loop. These let sd be a full git wrapper for routine
  // navigation so you never drop to raw `git`. Raw `git` stays available as the
  // explicit bypass for advanced operations (merge/rebase/cherry-pick/remote).
  const statusCmd = program
    .command("status")
    .description("Fast local snapshot: branch, changelists, opened files, conflicts, and freshness tokens")
    .option("-s, --summary", "Return only data.summary; omit the per-file, conflicts, caseCollisions, and diagnostics arrays")
    .action(lazyAction(async () => {
      const { registerStatus } = await import("./commands/status.js");
      return registerStatus(globals) as CommandAction;
    }));
  statusCmd.helpInformation = () => renderCommandHelp("status", resolveHelpOutput(globals));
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
      const { registerConfig } = await import("./commands/config.js");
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
      const { registerJournal } = await import("./commands/journal.js");
      return registerJournal(globals) as CommandAction;
    }));

  program
    .command("report [op] [zip]")
    .description("Create or inspect a diagnostic report bundle")
    .action(lazyAction(async () => {
      const { registerReport } = await import("./commands/report.js");
      return ((...args: unknown[]) => {
        return registerReport(globals)(
          args[0] as string | undefined,
          args[1] as string | undefined,
        );
      }) as CommandAction;
    }));
  // Workspace / metadata surface.
  program
    .command("sync")
    .description("Reconcile inbound and publish the current branch (pull + push)")
    .option("-r <remote>", "remote to reconcile against (default: 'origin')")
    .option("-f", "force overwrite of local changes")
    .option("-n", "preview without applying")
    .addOption(createNoHooksOption())
    .allowExcessArguments(true)
    .action(lazyAction(async () => {
      const { registerSync } = await import("./commands/sync.js");
      return ((cmdOpts: unknown, command: unknown) =>
        registerSync(globals)((command as Command).args, cmdOpts as { f?: boolean; n?: boolean; r?: string; noHooks?: boolean })) as CommandAction;
    }));
  program
    .command("rewind <path@rev>")
    .description("Rewind a single file to a past revision (HEAD unmoved)")
    .option("-n", "preview without rewinding")
    .option("-f", "rewind even when the file is opened")
    .action(lazyAction(async () => {
      const { registerRewind } = await import("./commands/rewind.js");
      return registerRewind(globals) as CommandAction;
    }));
  program
    .command("change [cl]")
    .description("Create, delete, or protect/unprotect a named pending changelist")
    .option("-d <cl>", "delete the specified pending changelist")
    .option("--block-submit <cl>", "mark the specified pending changelist as protected from submit")
    .option("--allow-submit <cl>", "remove submit protection from the specified pending changelist")
    .option("-m, --message <reason>", "optional reason to record when blocking submit")
    .action(lazyAction(async () => {
      const { registerChange } = await import("./commands/change.js");
      return registerChange(globals) as CommandAction;
    }));
  program
    .command("files <pattern...>")
    .description("List files in the depot matching pattern(s)")
    .action(lazyAction(async () => {
      const { registerFiles } = await import("./commands/files.js");
      return registerFiles(globals) as CommandAction;
    }));
  program
    .command("print <files...>")
    .description("Print contents of file(s) at a given revision (#have by default)")
    .option("-q", "quiet header")
    .action(lazyAction(async () => {
      const { registerPrint } = await import("./commands/print.js");
      return registerPrint(globals) as CommandAction;
    }));
  program
    .command("materialize <path>")
    .description("Return base (HEAD) and changelist-owned post-image content for one file")
    .option("-c <cl>", "changelist that owns the file (default: default)")
    .action(lazyAction(async () => {
      const { registerMaterialize } = await import("./commands/materialize.js");
      return registerMaterialize(globals) as CommandAction;
    }));
  program
    .command("describe <cls...>")
    .description("Describe one or more changelists (submitted = commit)")
    .action(lazyAction(async () => {
      const { registerDescribe } = await import("./commands/describe.js");
      return registerDescribe(globals) as CommandAction;
    }));
  program
    .command("annotate <path>")
    .description("Per-line blame for a file (path@rev for a specific revision)")
    .action(lazyAction(async () => {
      const { registerAnnotate } = await import("./commands/annotate.js");
      return registerAnnotate(globals) as CommandAction;
    }));
  program
    .command("history")
    .description("Consolidated code history: your streams and a bounded submitted tail")
    .option("-m <count>", "max number of submitted changes to include")
    .action(lazyAction(async () => {
      const { registerHistory } = await import("./commands/history.js");
      return registerHistory(globals) as CommandAction;
    }));
  program
    .command("filelog <files...>")
    .description("Show revision history for file(s)")
    .option("-m <count>", "max revisions per file")
    .action(lazyAction(async () => {
      const { registerFilelog } = await import("./commands/filelog.js");
      return registerFilelog(globals) as CommandAction;
    }));
  const shelf = program
    .command("shelf")
    .description("Manage shelf archives for pending changelists");
  shelf
    .command("save <cl>")
    .description("Save the opened files in a pending changelist as a shelf")
    .action(lazyAction(async () => {
      const { registerShelveSave } = await import("./commands/shelve.js");
      return registerShelveSave(globals) as CommandAction;
    }));
  shelf
    .command("list")
    .description("List existing shelves")
    .action(lazyAction(async () => {
      const { registerShelveList } = await import("./commands/shelve.js");
      return registerShelveList(globals) as CommandAction;
    }));
  shelf
    .command("show <id>")
    .description("Show the files in a shelf")
    .action(lazyAction(async () => {
      const { registerShelveShow } = await import("./commands/shelve.js");
      return registerShelveShow(globals) as CommandAction;
    }));
  shelf
    .command("restore <id>")
    .description("Restore a shelf into a pending changelist")
    .option("-c <cl>", "target changelist (default: default)")
    .option("--keep", "keep the shelf after restoring instead of consuming it")
    .action(lazyAction(async () => {
      const { registerShelfRestore } = await import("./commands/shelfRestore.js");
      return registerShelfRestore(globals) as CommandAction;
    }));
  shelf
    .command("delete <id>")
    .description("Delete a shelf")
    .action(lazyAction(async () => {
      const { registerShelveDelete } = await import("./commands/shelve.js");
      return registerShelveDelete(globals) as CommandAction;
    }));
  program.command("help [topic]").description("Show help for a command or topic").action(lazyAction(async () => {
    const { registerHelp } = await import("./commands/help.js");
    return registerHelp(globals, program) as CommandAction;
  }));
  program
    .command("label <name>")
    .description("Create, annotate, or delete a label (git tag)")
    .option("-o", "delete the label instead of creating")
    .option("-t <msg>", "create an annotated label with this message")
    .action(lazyAction(async () => {
      const { registerLabel } = await import("./commands/label.js");
      return registerLabel(globals) as CommandAction;
    }));
  program
    .command("labels [pattern]")
    .description("List labels (git tags) matching optional substring pattern")
    .action(lazyAction(async () => {
      const { registerLabels } = await import("./commands/label.js");
      return registerLabels(globals) as CommandAction;
    }));

  program
    .command("pack [change]")
    .description("Pack a changelist into a portable .dpk archive")
    .option("-o <file>", "output .dpk path (default: <cl>.dpk)")
    .option("--from-diff <file>", "pack a captured sd diff JSON output")
    .option("--inspect <file>", "inspect a .dpk archive")
    .option("--verify <file>", "verify a .dpk archive")
    .action(lazyAction(async () => {
      const { registerPack } = await import("./commands/pack.js");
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
      const { registerApply } = await import("./commands/apply.js");
      return registerApply(globals) as CommandAction;
    }));

  program
    .command("recovery [op]")
    .description("Inspect, export, import, or repair soda recovery state")
    .option("-o, --output <file>", "export: output state archive path")
    .option("--from <file>", "input state archive path")
    .action(lazyAction(async () => {
      const { registerRecovery } = await import("./commands/recovery.js");
      return registerRecovery(globals) as CommandAction;
    }));

  program
    .command("repair")
    .description("Preview or execute a safe default-stream repair transaction")
    .option("--preview", "Preview the repair plan without opening a durable transaction.")
    .option("--publish", "Publish the repaired tip after verification.")
    .action(lazyAction(async () => {
      const { registerRepair } = await import("./commands/repair.js");
      return registerRepair(globals) as CommandAction;
    }));

  const sidequestCmd = program
    .command("sidequest [op] [name]")
    .description("Manage sidequests (disposable local worktrees bound to a stream). Run `sd sidequest` for the subcommand list.")
    .option("--root <dir>", "directory to create the sidequest worktree under")
    .option("--setup <mode>", "start: dependency bootstrap mode (auto|install|off); default from sidequest.setup config")
    .option("--owner <id>", "associate an opaque owner id with the sidequest for owner-scoped list/abandon/finish")
    .option("--sparse <paths...>", "start: create a sparse worktree with the given in-cone paths; overrides sidequest.sparse")
    .option("--all", "finish: fold every sidequest in this repo")
    .option("-d, --description <text>", "finish: use this authored description as the merge subject and body")
    .option("--to <tip>", "recover: reset the sidequest stream to this known-good tip")
    .option("--dry-run", "finish: report the finish plan without mutating")
    .option("--force", "finish: skip the configured finish check and record the bypass on the merge commit")
    .option("-f", "force abandon even if the sidequest has uncommitted work")
    .action(lazyAction(async () => {
      const { registerSidequest } = await import("./commands/sidequest.js");
      return registerSidequest(globals) as CommandAction;
    }));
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
    const e = err as { code?: string; exitCode?: number; message?: string };
    const isCommanderError = typeof e.code === "string" && e.code.startsWith("commander.");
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
      host.exit(typeof e.exitCode === "number" && e.exitCode !== 0 ? e.exitCode : 1);
    }
    // A non-commander rejection is a genuine internal failure, not a usage error.
    // Mirror runtime.ts: report it as an internal error on stderr, exit 2.
    const msg = err instanceof Error ? err.message : String(err);
    host.err(`soda: internal error: ${msg}\n`);
    host.exit(2);
  });
}
