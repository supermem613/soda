export type CommandEffect = "read" | "write" | "network" | "local";

export type FlagType = "boolean" | "string" | "number";

export interface FlagSpec {
  name: string;
  type: FlagType;
  summary: string;
  default?: boolean | string | number;
}

export interface CommandSpec {
  path: string[];
  summary: string;
  effect: CommandEffect;
  input: {
    positionals: string[];
    flags: FlagSpec[];
  };
  output: {
    documented: boolean;
    schema?: string;
  };
  examples: string[];
}

export const commandSpecs: CommandSpec[] = [
  {
    path: ["doctor"],
    summary: "Verify environment and configuration.",
    effect: "read",
    input: {
      positionals: [],
      flags: [
        {
          name: "--json",
          type: "boolean",
          summary: "Emit machine-readable JSON instead of human output.",
        },
      ],
    },
    output: {
      documented: true,
      schema: "HealthCheckResult[]",
    },
    examples: ["doctor --json"],
  },
  {
    path: ["schema"],
    summary: "Emit the machine-readable command catalog.",
    effect: "read",
    input: {
      positionals: ["path"],
      flags: [
        {
          name: "--summary",
          type: "boolean",
          summary: "Return only version, command count, and command paths.",
        },
      ],
    },
    output: {
      documented: true,
      schema: "CommandCatalog",
    },
    examples: ["schema", "schema doctor --summary"],
  },
  {
    path: ["update"],
    summary: "Self-update this soda checkout with git pull, npm install, and rebuild.",
    effect: "write",
    input: {
      positionals: [],
      flags: [
        {
          name: "--json",
          type: "boolean",
          summary: "Emit machine-readable JSON instead of human output.",
        },
      ],
    },
    output: {
      documented: true,
      schema: "UpdateResult",
    },
    examples: ["update --json"],
  },
  { path: ["info"], summary: "Display client/server/user info.", effect: "read", input: { positionals: [], flags: [] }, output: { documented: true, schema: "ClientInfo" }, examples: ["info", "info -ztag"] },
  { path: ["where"], summary: "Show repo-relative and absolute path mappings for file(s).", effect: "read", input: { positionals: ["files"], flags: [] }, output: { documented: true, schema: "PathMapping[]" }, examples: ["where src/main.ts"] },
  { path: ["edit"], summary: "Open file(s) for edit.", effect: "local", input: { positionals: ["files"], flags: [{ name: "-c", type: "string", summary: "Target changelist." }] }, output: { documented: true, schema: "OpenedFile[]" }, examples: ["edit src/main.ts", "edit -c 1234.5 src/x.ts"] },
  { path: ["add"], summary: "Open file(s) for add.", effect: "local", input: { positionals: ["files"], flags: [{ name: "-c", type: "string", summary: "Target changelist." }] }, output: { documented: true, schema: "OpenedFile[]" }, examples: ["add new.ts"] },
  { path: ["delete"], summary: "Open file(s) for delete.", effect: "local", input: { positionals: ["files"], flags: [{ name: "-c", type: "string", summary: "Target changelist." }] }, output: { documented: true, schema: "OpenedFile[]" }, examples: ["delete old.ts"] },
  { path: ["opened"], summary: "List opened files.", effect: "read", input: { positionals: [], flags: [{ name: "-c", type: "string", summary: "Filter CL." }, { name: "-a", type: "boolean", summary: "All CLs." }] }, output: { documented: true, schema: "OpenedFile[]" }, examples: ["opened", "opened -a"] },
  { path: ["revert"], summary: "Discard pending changes for file(s).", effect: "local", input: { positionals: ["files"], flags: [{ name: "-c", type: "string", summary: "Filter CL." }, { name: "-a", type: "boolean", summary: "Revert all opened files." }] }, output: { documented: true, schema: "RevertedFile[]" }, examples: ["revert src/main.ts", "revert -a"] },
  { path: ["reopen"], summary: "Move opened files between pending changelists.", effect: "local", input: { positionals: ["files"], flags: [{ name: "-c", type: "string", summary: "Target changelist." }] }, output: { documented: true, schema: "OpenedFile[]" }, examples: ["reopen -c 1234.5 src/main.ts"] },
  { path: ["diff"], summary: "Diff opened files against have-revision.", effect: "read", input: { positionals: ["files"], flags: [{ name: "-c", type: "string", summary: "Filter CL." }] }, output: { documented: true, schema: "FileDiff[]" }, examples: ["diff"] },
  { path: ["submit"], summary: "Submit a pending changelist as a git commit.", effect: "write", input: { positionals: [], flags: [{ name: "-c", type: "string", summary: "CL to submit." }, { name: "-d", type: "string", summary: "Description override." }] }, output: { documented: true, schema: "SubmitResult" }, examples: ["submit -d 'fix'"] },
  { path: ["pull"], summary: "Reconcile the current branch inbound (no push).", effect: "network", input: { positionals: [], flags: [{ name: "-r", type: "string", summary: "Remote to reconcile against (default: origin)." }, { name: "-n", type: "boolean", summary: "Preview." }, { name: "-f", type: "boolean", summary: "Force overwrite of local changes." }] }, output: { documented: true, schema: "ReconcileResult" }, examples: ["pull", "pull -r upstream", "pull -n"] },
  { path: ["push"], summary: "Publish the current branch with a plain fast-forward push.", effect: "network", input: { positionals: [], flags: [{ name: "-r", type: "string", summary: "Remote to publish to (default: origin)." }, { name: "-n", type: "boolean", summary: "Preview." }] }, output: { documented: true, schema: "PushResult" }, examples: ["push", "push -r upstream"] },
  { path: ["status"], summary: "Unified working-tree view: branch, upstream divergence, and opened files by changelist.", effect: "read", input: { positionals: [], flags: [] }, output: { documented: true, schema: "StatusView" }, examples: ["status", "status --json"] },
  { path: ["branch"], summary: "List, create, or delete branches.", effect: "local", input: { positionals: ["name"], flags: [{ name: "-d", type: "string", summary: "Delete the named branch." }] }, output: { documented: true, schema: "BranchRef[]" }, examples: ["branch", "branch feature-x", "branch -d feature-x"] },
  { path: ["switch"], summary: "Switch to another branch (use -c to create it first).", effect: "local", input: { positionals: ["name"], flags: [{ name: "-c", type: "boolean", summary: "Create the branch at HEAD before switching." }] }, output: { documented: true, schema: "SwitchResult" }, examples: ["switch main", "switch -c feature-x"] },
  { path: ["sync"], summary: "Reconcile inbound and publish (pull + push), or sync the workspace to a revision.", effect: "network", input: { positionals: ["files"], flags: [{ name: "-r", type: "string", summary: "Remote to reconcile against (default: origin)." }, { name: "-f", type: "boolean", summary: "Force." }, { name: "-n", type: "boolean", summary: "Preview." }] }, output: { documented: true, schema: "ReconcileResult" }, examples: ["sync", "sync @1a2b3c4", "sync -n"] },
  { path: ["change"], summary: "Create, edit, or delete a pending CL.", effect: "local", input: { positionals: ["cl"], flags: [{ name: "-d", type: "string", summary: "Delete CL." }, { name: "-o", type: "boolean", summary: "Output form." }, { name: "-i", type: "boolean", summary: "Read form from stdin." }] }, output: { documented: true, schema: "ChangeResult" }, examples: ["change fix-auth  (create named CL)", "change -i  (pipe form on stdin)", "change -d 1234.5  (delete CL)"] },
  { path: ["fstat"], summary: "Tagged file metadata.", effect: "read", input: { positionals: ["files"], flags: [{ name: "-Ro", type: "boolean", summary: "Opened only." }] }, output: { documented: true, schema: "FileStat[]" }, examples: ["fstat src/main.ts"] },
  { path: ["files"], summary: "List tracked files matching pattern(s).", effect: "read", input: { positionals: ["patterns"], flags: [] }, output: { documented: true, schema: "FileEntry[]" }, examples: ["files src/...", "files README.md"] },
  { path: ["have"], summary: "List files synced to workspace.", effect: "read", input: { positionals: ["patterns"], flags: [] }, output: { documented: true, schema: "HaveEntry[]" }, examples: ["have"] },
  { path: ["print"], summary: "Print file contents at revision.", effect: "read", input: { positionals: ["files"], flags: [{ name: "-q", type: "boolean", summary: "Quiet header." }] }, output: { documented: true, schema: "FileContent" }, examples: ["print src/main.ts"] },
  { path: ["describe"], summary: "Describe changelist(s).", effect: "read", input: { positionals: ["cls"], flags: [{ name: "-s", type: "boolean", summary: "Short (no diff)." }] }, output: { documented: true, schema: "ChangeDescription[]" }, examples: ["describe 1234.5"] },
  { path: ["changes"], summary: "List submitted or pending changelists.", effect: "read", input: { positionals: ["patterns"], flags: [{ name: "-m", type: "number", summary: "Max count." }, { name: "-u", type: "string", summary: "Filter by author." }, { name: "-s", type: "string", summary: "'submitted' (default) or 'pending'." }] }, output: { documented: true, schema: "ChangeRef[]" }, examples: ["changes -m 10", "changes -u alice", "changes -s pending"] },
  { path: ["pending"], summary: "List pending changelists.", effect: "read", input: { positionals: [], flags: [] }, output: { documented: true, schema: "PendingChange[]" }, examples: ["pending"] },
  { path: ["filelog"], summary: "Show revision history for file(s).", effect: "read", input: { positionals: ["files"], flags: [{ name: "-m", type: "number", summary: "Max per file." }] }, output: { documented: true, schema: "FileRevision[]" }, examples: ["filelog src/main.ts"] },
  { path: ["shelve"], summary: "Shelve files in a pending CL.", effect: "local", input: { positionals: [], flags: [{ name: "-c", type: "string", summary: "Target CL." }, { name: "-d", type: "boolean", summary: "Delete shelf." }] }, output: { documented: true, schema: "ShelveResult" }, examples: ["shelve -c 1234.5"] },
  { path: ["unshelve"], summary: "Restore shelved changes.", effect: "local", input: { positionals: [], flags: [{ name: "-s", type: "string", summary: "Source CL." }, { name: "-c", type: "string", summary: "Target CL." }] }, output: { documented: true, schema: "UnshelveResult" }, examples: ["unshelve -s 1234.5"] },
  { path: ["label"], summary: "Create or delete a label (git tag).", effect: "local", input: { positionals: ["name"], flags: [{ name: "-o", type: "boolean", summary: "Delete label." }, { name: "-t", type: "string", summary: "Annotated message." }] }, output: { documented: true, schema: "LabelResult" }, examples: ["label release-2024-q1", "label -t 'GA' release-2024-q1", "label -o release-2024-q1"] },
  { path: ["labels"], summary: "List labels (git tags).", effect: "read", input: { positionals: ["pattern"], flags: [] }, output: { documented: true, schema: "LabelRef[]" }, examples: ["labels", "labels release-*"] },
  { path: ["undo"], summary: "Undo a previously submitted changelist into a new pending CL.", effect: "local", input: { positionals: ["change"], flags: [{ name: "-f", type: "boolean", summary: "Overwrite later submitted changes with parent content." }] }, output: { documented: true, schema: "UndoResult" }, examples: ["undo 1234.5", "undo 1234.5 -f"] },
  { path: ["pack"], summary: "Pack a changelist into a portable .dpk archive.", effect: "local", input: { positionals: ["change"], flags: [{ name: "-o", type: "string", summary: "Output .dpk path (default: <cl>.dpk)." }] }, output: { documented: true, schema: "PackResult" }, examples: ["pack 1234.5", "pack default -o my.dpk"] },
  { path: ["apply"], summary: "Apply a .dpk archive into a new pending changelist.", effect: "write", input: { positionals: ["file"], flags: [{ name: "-f", type: "boolean", summary: "Bypass base-revision mismatch and overwrite working files." }, { name: "-c", type: "string", summary: "Apply into existing/named pending CL (default: mint new)." }] }, output: { documented: true, schema: "ApplyResult" }, examples: ["apply my.dpk", "apply -f my.dpk", "apply -c default my.dpk", "apply -c a1b2.3 my.dpk"] },
  { path: ["help"], summary: "Show help for a command or topic.", effect: "read", input: { positionals: ["topic"], flags: [] }, output: { documented: false }, examples: ["help edit"] },
];

function pathMatchesPrefix(path: string[], prefix: string[]): boolean {
  return prefix.every((part, index) => path[index] === part);
}

export function buildSchema(cliVersion: string, pathPrefix: string[] = [], summary = false) {
  const commands = commandSpecs.filter((command) => pathMatchesPrefix(command.path, pathPrefix));
  if (summary) {
    return {
      schemaVersion: 1,
      cliVersion,
      commandCount: commands.length,
      commandPaths: commands.map((command) => command.path),
    };
  }

  return {
    schemaVersion: 1,
    cliVersion,
    envelope: {
      stdout: "Machine-readable JSON by default for non-interactive commands. Pass --text (or -ztag) to opt into human/tagged rendering.",
      stderr: "progress, diagnostics, and human narration",
      successEnvelope: ["ok", "command", "data", "warnings"],
      errorEnvelope: ["ok", "command", "error", "hint"],
    },
    globalFlags: [
      {
        name: "--json",
        type: "boolean",
        summary: "Force JSON output. This is already the default for non-interactive commands.",
      },
      {
        name: "--text",
        type: "boolean",
        summary: "Render SD-style human text instead of JSON. The documented bypass for humans.",
      },
      {
        name: "-ztag",
        type: "boolean",
        summary: "Render tagged (ztag) output instead of JSON.",
      },
      {
        name: "--help",
        type: "boolean",
        summary: "Show command help.",
      },
      {
        name: "--version",
        type: "boolean",
        summary: "Show CLI version.",
      },
    ],
    commands,
    errorCodes: [],
    exitCodes: [
      {
        code: 0,
        meaning: "Success.",
      },
      {
        code: 1,
        meaning: "Command failed.",
      },
    ],
  };
}
