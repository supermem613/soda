/**
 * Single source of truth for the `sd sidequest` subcommand catalog. The
 * sidequest command folds every subcommand into a positional `[op]`, so
 * Commander cannot enumerate them on its own. Both the CLI route and the main
 * program point their `helpInformation()` at renderSidequestHelp, and bare
 * `sd sidequest` prints the same text, so this list is the only place the verbs
 * are described.
 */
export interface SidequestSubcommand {
  usage: string;
  summary: string;
}

export const SIDEQUEST_SUBCOMMANDS: readonly SidequestSubcommand[] = [
  { usage: "sd sidequest start <name> [--owner <id>] [--sparse <paths...>]", summary: "Fork a stream off the current state into a linked worktree. Uses sidequest.sparse when --sparse is omitted." },
  { usage: "sd sidequest list [--owner <id>]", summary: "List active sidequests as JSON. Scopes to the current repo, or all repos when run outside one." },
  { usage: "sd sidequest finish [<name>] [--owner <id>] [--all] [--dry-run]", summary: "Fold the sidequest stream back into its origin. --owner/--all finish every matching sidequest in one batch, auto-refreshing co-based entries. --dry-run previews the plan and review commands." },
  { usage: "sd sidequest refresh [<name>]", summary: "Bring current origin changes into the sidequest worktree before finishing." },
  { usage: "sd sidequest history", summary: "List finished (merged) sidequests from their finish receipts." },
  { usage: "sd sidequest inspect <mergeCommit|name>", summary: "Show the merge record for one finished sidequest." },
  { usage: "sd sidequest review <name|mergeCommit>", summary: "Emit review commands for an active or finished sidequest." },
  { usage: "sd sidequest abandon <name> [--owner <id>] [-f]", summary: "Remove a sidequest without finishing. -f discards uncommitted work." },
  { usage: "sd sidequest path <name>", summary: "Print the sidequest worktree absolute path." },
  { usage: "sd sidequest diagnose [<name>]", summary: "Report sidequest invariants and origin drift." },
  { usage: "sd sidequest recover <name> --to <tip>", summary: "Reset a sidequest stream and worktree to a known-good tip." },
];
interface SidequestOption {
  flag: string;
  summary: string;
}

const SIDEQUEST_OPTIONS: readonly SidequestOption[] = [
  { flag: "--root <dir>", summary: "start: directory to create the sidequest worktree under." },
  { flag: "--owner <id>", summary: "start/list/abandon/finish: assign or filter by owner id." },
  { flag: "--sparse <paths...>", summary: "start: create a sparse worktree with the given in-cone paths; overrides sidequest.sparse." },
  { flag: "--all", summary: "finish: fold every sidequest in this repo in one batch." },
  { flag: "--to <tip>", summary: "recover: reset the sidequest stream to this known-good tip." },
  { flag: "--dry-run", summary: "finish: report the finish plan without mutating." },
  { flag: "-f", summary: "abandon: force even if the sidequest has uncommitted work." },
];

/**
 * Render the full `sd sidequest` help text: a usage line, every subcommand with
 * its one-line summary, and the shared options. Bare `sd sidequest`, `sd help
 * sidequest`, and `sd sidequest --help` all print this.
 */
export function renderSidequestHelp(): string {
  const lines: string[] = [];
  lines.push("Usage: sd sidequest [subcommand] [name] [options]");
  lines.push("");
  lines.push("Manage sidequests: disposable local worktrees bound 1:1 to a stream. Remote");
  lines.push("pull/push/sync are blocked while a sidequest is active.");
  lines.push("");
  lines.push("Subcommands:");
  const usageWidth = Math.max(...SIDEQUEST_SUBCOMMANDS.map((s) => s.usage.length));
  for (const sub of SIDEQUEST_SUBCOMMANDS) {
    lines.push(`  ${sub.usage.padEnd(usageWidth)}  ${sub.summary}`);
  }
  lines.push("");
  lines.push("Options:");
  const flagWidth = Math.max(...SIDEQUEST_OPTIONS.map((o) => o.flag.length));
  for (const opt of SIDEQUEST_OPTIONS) {
    lines.push(`  ${opt.flag.padEnd(flagWidth)}  ${opt.summary}`);
  }
  lines.push("");
  lines.push("Bare `sd sidequest` prints this help. Run `sd sidequest list` for the JSON list.");
  return `${lines.join("\n")}\n`;
}
