#!/usr/bin/env node

import { Command } from "commander";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
import { doctorCommand } from "./commands/doctor.js";
import { schemaCommand } from "./commands/schema.js";
import { updateCommand } from "./commands/update.js";
import { preprocessArgv } from "./grammar/preprocess.js";
import { registerInfo } from "./commands/info.js";
import { registerWhere } from "./commands/where.js";
import { registerEdit } from "./commands/edit.js";
import { registerAdd } from "./commands/add.js";
import { registerDelete } from "./commands/delete.js";
import { registerOpened } from "./commands/opened.js";
import { registerRevert } from "./commands/revert.js";
import { registerDiff } from "./commands/diff.js";
import { registerSubmit } from "./commands/submit.js";
import { registerPull } from "./commands/pull.js";
import { registerPush } from "./commands/push.js";
import { registerChange } from "./commands/change.js";
import { registerFstat } from "./commands/fstat.js";
import { registerFiles } from "./commands/files.js";
import { registerHave } from "./commands/have.js";
import { registerPrint } from "./commands/print.js";
import { registerDescribe } from "./commands/describe.js";
import { registerChanges } from "./commands/changes.js";
import { registerPending } from "./commands/pending.js";
import { registerFilelog } from "./commands/filelog.js";
import { registerShelve } from "./commands/shelve.js";
import { registerUnshelve } from "./commands/unshelve.js";
import { registerSync } from "./commands/sync.js";
import { registerHelp } from "./commands/help.js";
import { registerReopen } from "./commands/reopen.js";
import { registerLabel, registerLabels } from "./commands/label.js";
import { registerUndo } from "./commands/undo.js";
import { registerPack } from "./commands/pack.js";
import { registerApply } from "./commands/apply.js";
import { registerStatus } from "./commands/status.js";
import { registerBranch } from "./commands/branch.js";
import { registerSwitch } from "./commands/switch.js";

const pkgPath = join(dirname(fileURLToPath(import.meta.url)), "..", "package.json");
const VERSION = (JSON.parse(readFileSync(pkgPath, "utf8")) as { version: string }).version;

// Strip SD-specific globals (-ztag, -Mj, -G, --json, -u, -p, -P, -d, -i, -M, -Z)
// before commander sees them. commander would otherwise mis-parse these.
const argv = process.argv.slice(2);
const { globals, remaining } = preprocessArgv(argv);

const program = new Command();

// Lock commander's help to a fixed width so output is identical across TTY,
// piped, and CI invocations. Without this the golden corpus would flake on
// any line that is close to the terminal-width wrap boundary.
program.configureHelp({ helpWidth: 80 });

program
  .name("sd")
  .description("Source Depot-style (sd) CLI for git repos")
  .version(VERSION);

program
  .command("doctor")
  .description("Health check: verify environment and configuration")
  .option("--json", "Emit machine-readable JSON instead of human output")
  .action(doctorCommand);

program
  .command("schema [path...]")
  .description("Emit the machine-readable command catalog")
  .option("--summary", "Return only version, command count, and command paths")
  .action((pathArgs: string[] | undefined, opts: { summary?: boolean }) => schemaCommand(pathArgs ?? [], opts, VERSION));

program
  .command("update")
  .description("Self-update: git pull, npm install, and rebuild sd")
  .option("--json", "Emit machine-readable JSON instead of human output")
  .action(updateCommand);

// Opened-files surface.
program.command("info").description("Display client/server/user info").action(registerInfo(globals));
program.command("where [files...]").description("Show depot/client/local path mappings").action(registerWhere(globals));
program
  .command("edit <files...>")
  .description("Open file(s) for edit in a pending changelist")
  .option("-c <cl>", "target changelist name (default: 'default')")
  .action(registerEdit(globals));
program
  .command("add <files...>")
  .description("Open file(s) for add")
  .option("-c <cl>", "target changelist name (default: 'default')")
  .action(registerAdd(globals));
program
  .command("delete <files...>")
  .description("Open file(s) for delete")
  .option("-c <cl>", "target changelist name (default: 'default')")
  .action(registerDelete(globals));
program
  .command("opened")
  .description("List opened files")
  .option("-c <cl>", "filter by changelist")
  .option("-a", "list all changelists")
  .option("-p, --pretty", "grouped-by-CL pretty output with action colors (sdop-style)")
  .action(registerOpened(globals));
program
  .command("revert [files...]")
  .description("Discard pending changes for file(s)")
  .option("-c <cl>", "filter by changelist")
  .option("-a", "revert all opened files (use with -c to limit to one CL)")
  .action(registerRevert(globals));
program
  .command("reopen <files...>")
  .description("Move opened files between pending changelists")
  .option("-c <cl>", "target changelist")
  .action(registerReopen(globals));
program
  .command("diff [files...]")
  .description("Diff opened files against have-revision")
  .option("-c <cl>", "filter by changelist")
  .action(registerDiff(globals));
program
  .command("submit")
  .description("Submit a pending changelist as a git commit")
  .option("-c <cl>", "changelist to submit (default: 'default')")
  .option("-d <description>", "override changelist description")
  .action(registerSubmit(globals));
program
  .command("pull")
  .description("Reconcile the current branch inbound (union append-only, fast-forward the workspace; no push)")
  .option("-r <remote>", "remote to reconcile against (default: 'origin')")
  .option("-n", "preview without applying")
  .option("-f", "force overwrite of local changes")
  .action(registerPull(globals));
program
  .command("push")
  .description("Publish the current branch with a plain fast-forward push")
  .option("-r <remote>", "remote to publish to (default: 'origin')")
  .option("-n", "preview without pushing")
  .action(registerPush(globals));

// Git-wrapper daily loop. These let sd be a full git wrapper for routine
// navigation so you never drop to raw `git`. Raw `git` stays available as the
// explicit bypass for advanced operations (merge/rebase/cherry-pick/remote).
program
  .command("status")
  .description("Unified working-tree view: branch, upstream divergence, and opened files by changelist")
  .action(registerStatus(globals));
program
  .command("branch [name]")
  .description("List, create, or delete branches")
  .option("-d <name>", "delete the named branch")
  .action(registerBranch(globals));
program
  .command("switch <name>")
  .description("Switch to another branch (use -c to create it first)")
  .option("-c", "create the branch at HEAD before switching")
  .action(registerSwitch(globals));

// Workspace / metadata surface.
program
  .command("sync [files...]")
  .description("Reconcile inbound and publish (pull + push), or sync the workspace to a revision")
  .option("-r <remote>", "remote to reconcile against (default: 'origin')")
  .option("-f", "force overwrite of local changes")
  .option("-n", "preview without applying")
  .action(registerSync(globals));
program
  .command("change [cl]")
  .description("Create, edit, or delete a pending changelist")
  .option("-d <cl>", "delete the specified pending changelist")
  .option("-o", "output the form to stdout (non-interactive)")
  .option("-i", "read form from stdin")
  .action(registerChange(globals));
program
  .command("fstat <files...>")
  .description("Tagged file metadata")
  .option("--Ro", "limit to opened files")
  .action(registerFstat(globals));
program
  .command("files <pattern...>")
  .description("List files in the depot matching pattern(s)")
  .action(registerFiles(globals));
program
  .command("have [pattern...]")
  .description("List files synced to workspace (have-revisions)")
  .action(registerHave(globals));
program
  .command("print <files...>")
  .description("Print contents of file(s) at a given revision (#have by default)")
  .option("-q", "quiet header")
  .action(registerPrint(globals));
program
  .command("describe <cls...>")
  .description("Describe one or more changelists (submitted = commit)")
  .option("-s", "short (no diff)")
  .action(registerDescribe(globals));
program
  .command("changes [pattern...]")
  .alias("log")
  .description("List submitted or pending changelists matching pattern(s)")
  .option("-m <count>", "max number of changes to list")
  .option("-u <user>", "filter by author (substring match against name or email)")
  .option("-s <status>", "'submitted' (default) walks git log; 'pending' scans sidecar")
  .action(registerChanges(globals));
program
  .command("pending")
  .description("List pending changelists in this workspace")
  .action(registerPending(globals));
program
  .command("filelog <files...>")
  .description("Show revision history for file(s)")
  .option("-m <count>", "max revisions per file")
  .action(registerFilelog(globals));
program
  .command("shelve")
  .description("Shelve files in a pending changelist (P4-style)")
  .option("-c <cl>", "shelve a specific changelist (default: 'default')")
  .option("-d", "delete shelf instead of creating")
  .action(registerShelve(globals));
program
  .command("unshelve")
  .description("Restore shelved changes into a pending changelist")
  .option("-s <cl>", "shelf changelist source")
  .option("-c <cl>", "target changelist (default: 'default')")
  .action(registerUnshelve(globals));
program.command("help [topic]").description("Show help for a command or topic").action(registerHelp(globals, program));
program
  .command("label <name>")
  .description("Create, annotate, or delete a label (git tag)")
  .option("-o", "delete the label instead of creating")
  .option("-t <msg>", "create an annotated label with this message")
  .action(registerLabel(globals));
program
  .command("labels [pattern]")
  .description("List labels (git tags) matching optional substring pattern")
  .action(registerLabels(globals));

program
  .command("undo <change>")
  .description("Undo a previously submitted changelist into a new pending CL")
  .option("-f", "overwrite later submitted changes to the affected files with parent content")
  .action(registerUndo(globals));

program
  .command("pack <change>")
  .description("Pack a changelist into a portable .dpk archive")
  .option("-o <file>", "output .dpk path (default: <cl>.dpk)")
  .action(registerPack(globals));

program
  .command("apply <file>")
  .description("Apply a .dpk archive into a new pending changelist")
  .option("-f", "bypass base-revision mismatch and overwrite working files")
  .option("-c <cl>", "apply into existing/named pending CL (default: mint new)")
  .action(registerApply(globals));

if (remaining.length === 0) {
  process.stdout.write(`sd v${VERSION} (soda)\n\n`);
  program.outputHelp();
  // SD canonical: invoking the bare client with no command is an error; the
  // help printed above is the "what to do" hint.
  process.exit(1);
}

// Splice the cleaned argv back together (node + script + remaining).
program.parseAsync(["node", "sd", ...remaining]).catch((err) => {
  process.stderr.write((err instanceof Error ? err.message : String(err)) + "\n");
  process.exit(1);
});
