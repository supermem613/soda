export type CommandEffect = "read" | "write" | "network" | "local";

import { SCHEMA_VERSION } from "./formatters/index.js";
import { isRuntimeString } from "./domain/runtime-type.js";

export type FlagType = "boolean" | "string" | "number";

export interface FlagSpec {
  name: string;
  type: FlagType;
  value?: string;
  summary: string;
  default?: boolean | string | number;
}

export interface HelpArgumentSpec {
  name: string;
  summary: string;
}

export interface HelpPositionalSpec {
  name: string;
  required: boolean;
}

export interface HelpExampleSpec {
  label: string;
  command: string;
  explanation?: string;
}

export interface HelpSeeAlsoSpec {
  label: string;
  command: string;
}

export interface HelpExitCodeSpec {
  code: number;
  summary: string;
}

export type GitEquivalenceCoverage = "full" | "partial" | "none" | "native";

export interface GitEquivalenceEntry {
  git: string;
  intent: string;
  coverage: GitEquivalenceCoverage;
  sd?: string;
}

export interface CommandSpec {
  path: string[];
  summary: string;
  effect: CommandEffect;
  input: {
    positionals: HelpPositionalSpec[];
    flags: FlagSpec[];
  };
  output: {
    documented: boolean;
    schema?: string;
  };
  examples: string[];
  description?: string;
  usage?: string;
  arguments?: HelpArgumentSpec[];
  labeledExamples?: HelpExampleSpec[];
  criticalCases?: string[];
  pitfalls?: string[];
  seeAlso?: Array<string | HelpSeeAlsoSpec>;
  exitCodes?: HelpExitCodeSpec[];
  aliases?: string[];
  gitEquivalence?: GitEquivalenceEntry[];
}

type RawCommandSpec = Omit<CommandSpec, "input"> & {
  input: {
    positionals: Array<string | HelpPositionalSpec>;
    flags: FlagSpec[];
  };
  aliases?: string[];
};

function normalizeExamples(examples: readonly string[] | undefined, path: string[]): string[] {
  const normalized = (examples ?? [])
    .map((example) => example?.trim() ?? "")
    .filter((example) => example.length > 0);
  return normalized.length > 0 ? normalized : [`sd ${path.join(" ")}`];
}

function normalizeLabeledExamples(spec: RawCommandSpec, examples: string[]): HelpExampleSpec[] {
  if (Array.isArray(spec.labeledExamples) && spec.labeledExamples.some((example) => isRuntimeString(example?.label) && example.label.trim().length > 0)) {
    return spec.labeledExamples.map((example) => ({
      label: isRuntimeString(example?.label) && example.label.trim().length > 0 ? example.label : "Run",
      command: isRuntimeString(example?.command) && example.command.trim().length > 0 ? example.command : examples[0] ?? `sd ${spec.path.join(" ")}`,
      explanation: isRuntimeString(example?.explanation) && example.explanation.trim().length > 0 ? example.explanation : spec.summary,
    }));
  }
  if (examples.length === 0) {
    return [{ label: "Run", command: `sd ${spec.path.join(" ")}`, explanation: spec.summary }];
  }
  return examples.map((example, index) => ({
    label: index === 0 ? "Run" : `Example ${index + 1}`,
    command: example,
    explanation: spec.summary,
  }));
}

function normalizeSeeAlso(spec: RawCommandSpec): Array<string | HelpSeeAlsoSpec> {
  if (Array.isArray(spec.seeAlso) && spec.seeAlso.length > 0) {
    return spec.seeAlso;
  }
  return [{ label: "help", command: "sd help" }];
}

function normalizeExitCodes(spec: RawCommandSpec): HelpExitCodeSpec[] {
  if (Array.isArray(spec.exitCodes) && spec.exitCodes.length > 0) {
    return spec.exitCodes;
  }
  return [
    { code: 0, summary: "Command completed successfully." },
    { code: 1, summary: "The command failed." },
  ];
}

const POSITIONAL_REQUIRED_BY_PATH = {
  doctor: [],
  schema: [false],
  update: [],
  opened: [],
  revert: [false],
  add: [true],
  assign: [true],
  chunk: [true],
  chunks: [false],
  conflicts: [],
  resolve: [true],
  continue: [],
  abort: [],
  merge: [false],
  "merge abort": [],
  "merge continue": [],
  stream: [],
  "stream create": [true],
  "stream switch": [true],
  "stream delete": [true],
  "stream bind": [true],
  "stream unbind": [],
  "stream compact": [],
  diff: [false],
  review: [false, false],
  tdiff: [false],
  vdiff: [],
  submit: [],
  unsubmit: [],
  reword: [false],
  undo: [true],
  redo: [true],
  init: [false],
  connect: [true, false],
  clone: [true, false],
  pull: [false],
  push: [false],
  clean: [],
  status: [],
  config: [false, false],
  journal: [false],
  sync: [],
  rewind: [true],
  change: [false],
  "change delete": [true],
  files: [true],
  print: [true],
  materialize: [true],
  describe: [true],
  annotate: [true],
  history: [],
  filelog: [true],
  shelf: [],
  "shelf save": [false],
  "shelf show": [false],
  "shelf restore": [false],
  "shelf delete": [true],
  label: [false],
  "label delete": [true],
  labels: [false],
  pack: [false],
  apply: [true],
  recovery: [false],
  "recovery adopt": [true],
  report: [false],
  "report create": [],
  "report inspect": [true],
  help: [false],
  sidequest: [false, false],
  "sidequest reclaim": [false],
  uninit: [],
  dev: [],
};

// git -> sd equivalence manifest, keyed by command path. This is the single
// source of truth for docs/GIT-COVERAGE.md; renderGitCoverage() projects it
// and scripts/generate-git-coverage.mjs writes the projection into the doc's
// generated region. Add rows here, never by hand-editing the doc.
const GIT_EQUIVALENCE_BY_PATH = {
  status: [
    { git: "git status", intent: "See the current branch, upstream divergence, and changed files.", coverage: "full" },
    { git: "git rev-parse HEAD", intent: "Resolve the current commit to a full sha via data.summary.head.", coverage: "full" },
    { git: "git rev-parse --abbrev-ref HEAD", intent: "Read the current branch name via data.summary.branch.", coverage: "full" },
    { git: "git rev-parse --show-toplevel", intent: "Find the repository root path via data.summary.repoRoot.", coverage: "full" },
  ],
  history: [
    { git: "git log", intent: "Read commit history for the current stream.", coverage: "full" },
  ],
  filelog: [
    { git: "git log -S <text> -- <path>", intent: "Find file revisions where a literal text occurrence count changes.", coverage: "full", sd: "sd filelog -s <text> <path>" },
    { git: "git log -L <start>,<end>:<path>", intent: "Trace how an evolving line range changed across revisions.", coverage: "full", sd: "sd filelog -l <start>,<end> <path>" },
  ],
  describe: [
    { git: "git rev-parse <ref>", intent: "Resolve any revision (branch, tag, HEAD~n, short sha) to a full commit sha.", coverage: "full", sd: "sd describe <rev>" },
  ],
  annotate: [
    { git: "git blame", intent: "Attribute each line of a file to the commit that last changed it.", coverage: "full" },
    { git: "git blame <rev> -- <path>", intent: "Blame a file as of a specific revision.", coverage: "full", sd: "sd annotate <path>@<rev>" },
  ],
  diff: [
    { git: "git diff", intent: "Inspect working-tree changes as a structured per-file record.", coverage: "full" },
    { git: "git diff <a> <b>", intent: "Diff the committed delta between two revisions.", coverage: "full", sd: "sd diff -i <a> -t <b>" },
    { git: "git diff <a>..<b>", intent: "Diff the committed delta across a revision range.", coverage: "full", sd: "sd diff -i <a> -t <b>" },
  ],
  pull: [
    { git: "git fetch", intent: "Update remote-tracking refs without changing HEAD or the working tree.", coverage: "full", sd: "sd pull -e" },
  ],
  clean: [
    { git: "git clean -fd", intent: "Remove untracked files and directories from the working tree.", coverage: "full", sd: "sd clean" },
    { git: "git clean -fdx", intent: "Also remove ignored files and directories.", coverage: "full", sd: "sd clean -x" },
  ],
  unsubmit: [
    { git: "git reset HEAD^", intent: "Move a clean, unpublished, single-parent local tip to its parent while preserving its tree delta as pending work; dirty trees, merges, published tips, and unknown publication state are refused.", coverage: "partial", sd: "sd unsubmit" },
  ],
  stream: [
    { git: "git branch", intent: "List the working lines of development and see which one is current.", coverage: "full", sd: "sd stream" },
    { git: "git switch -c <b>", intent: "Create a named line of development and switch onto it.", coverage: "full", sd: "sd stream create <name>" },
    { git: "git switch <b>", intent: "Switch to an existing named line of development.", coverage: "full", sd: "sd stream switch <name>" },
    { git: "git checkout <b>", intent: "Switch to an existing named line of development (legacy spelling).", coverage: "full", sd: "sd stream switch <name>" },
    { git: "git branch -d <b>", intent: "Delete a named line of development.", coverage: "full", sd: "sd stream delete <name>" },
    { git: "unpushed tip-tree collapse", intent: "Collapse unpushed commits onto a verified base while keeping the tip tree and writing a recovery ref.", coverage: "native", sd: "sd stream compact" },
  ],
} as const;

function normalizeAliases(spec: RawCommandSpec): string[] {
  return Array.isArray(spec.aliases) && spec.aliases.every((alias) => isRuntimeString(alias)) ? spec.aliases : [];
}

function normalizePositionals(spec: RawCommandSpec): HelpPositionalSpec[] {
  const rawPositionals = Array.isArray(spec.input.positionals) ? spec.input.positionals : [];
  const requiredness = lookupBooleanList(POSITIONAL_REQUIRED_BY_PATH, spec.path.join(" ")) ?? [];
  return rawPositionals.map((position, index) => ({
    name: isRuntimeString(position) ? position : position.name,
    required: requiredness[index] ?? false,
  }));
}

function lookupBooleanList(map: { [commandPath: string]: boolean[] }, commandPath: string): boolean[] | undefined {
  return map[commandPath];
}

function gitEquivalenceByPath(commandPath: string): GitEquivalenceEntry[] | undefined {
  if (!Object.hasOwn(GIT_EQUIVALENCE_BY_PATH, commandPath)) {
    return undefined;
  }
  return [...GIT_EQUIVALENCE_BY_PATH[/* SAFETY: asserted as keyof typeof GIT_EQUIVALENCE_BY_PATH. */ commandPath as keyof typeof GIT_EQUIVALENCE_BY_PATH]];
}

function completeCommandSpecMetadata(spec: RawCommandSpec): CommandSpec {
  const examples = normalizeExamples(spec.examples, spec.path);
  return {
    ...spec,
    aliases: normalizeAliases(spec),
    input: {
      ...spec.input,
      positionals: normalizePositionals(spec),
      flags: spec.input.flags,
    },
    description: isRuntimeString(spec.description) && spec.description.trim().length > 0 ? spec.description : spec.summary,
    examples,
    labeledExamples: normalizeLabeledExamples(spec, examples),
    criticalCases: Array.isArray(spec.criticalCases) && spec.criticalCases.some((value) => isRuntimeString(value) && value.trim().length > 0)
      ? spec.criticalCases.filter((value): value is string => isRuntimeString(value) && value.trim().length > 0)
      : [spec.summary],
    pitfalls: Array.isArray(spec.pitfalls) && spec.pitfalls.some((value) => isRuntimeString(value) && value.trim().length > 0)
      ? spec.pitfalls.filter((value): value is string => isRuntimeString(value) && value.trim().length > 0)
      : ["Use `sd help` for command-specific guidance."],
    seeAlso: normalizeSeeAlso(spec),
    exitCodes: normalizeExitCodes(spec),
    gitEquivalence: spec.gitEquivalence ?? gitEquivalenceByPath(spec.path.join(" ")),
  };
}

export function validateCommandSpecs(specs: readonly CommandSpec[] = commandSpecs): string[] {
  const commandPaths = new Set(specs.map((spec) => spec.path.join(" ")));
  const failures: string[] = [];
  for (const spec of specs) {
    const path = spec.path.join(" ");
    const examples = Array.isArray(spec.examples)
      ? spec.examples.filter((example): example is string => isRuntimeString(example) && example.trim().length > 0)
      : [];
    if (examples.length === 0) {
      failures.push(`${path}: empty examples`);
    }

    const labeledExamples = Array.isArray(spec.labeledExamples) ? spec.labeledExamples : [];
    if (labeledExamples.length === 0 || labeledExamples.some((example) => !isRuntimeString(example?.label) || example.label.trim().length === 0)) {
      failures.push(`${path}: unlabeled examples`);
    }

    if (!Array.isArray(spec.exitCodes) || spec.exitCodes.length === 0) {
      failures.push(`${path}: missing exit codes`);
    }

    const seeAlsoReferences = Array.isArray(spec.seeAlso) ? spec.seeAlso : [];
    if (seeAlsoReferences.length === 0) {
      failures.push(`${path}: missing seeAlso`);
    }

    for (const reference of seeAlsoReferences) {
      const target = isRuntimeString(reference) ? reference : reference.command?.trim();
      if (!target) {
        failures.push(`${path}: empty seeAlso target`);
        continue;
      }
      const normalized = target.replace(/^sd\s+/i, "").replace(/^help\s+/i, "").trim();
      if (!commandPaths.has(normalized)) {
        failures.push(`${path}: dangling seeAlso target ${target}`);
      }
    }

    const coverageValues = new Set<GitEquivalenceCoverage>(["full", "partial", "none", "native"]);
    for (const entry of spec.gitEquivalence ?? []) {
      if (!isRuntimeString(entry.git) || entry.git.trim().length === 0) {
        failures.push(`${path}: gitEquivalence entry missing git command`);
      }
      if (!isRuntimeString(entry.intent) || entry.intent.trim().length === 0) {
        failures.push(`${path}: gitEquivalence entry for ${entry.git} missing intent`);
      }
      if (!coverageValues.has(entry.coverage)) {
        failures.push(`${path}: gitEquivalence entry for ${entry.git} has invalid coverage ${entry.coverage}`);
      }
      if (isRuntimeString(entry.sd)) {
        const sdTokens = entry.sd.replace(/^sd\s+/i, "").trim().split(/\s+/);
        const pathTokens: string[] = [];
        for (const token of sdTokens) {
          if (token.startsWith("-") || token.startsWith("<") || token === "--") {
            break;
          }
          pathTokens.push(token);
        }
        if (pathTokens.length === 0 || !commandPaths.has(pathTokens.join(" "))) {
          failures.push(`${path}: gitEquivalence entry for ${entry.git} targets unknown sd command ${entry.sd}`);
        }
      }
    }
  }

  for (const mappedPath of Object.keys(GIT_EQUIVALENCE_BY_PATH)) {
    if (!commandPaths.has(mappedPath)) {
      failures.push(`GIT_EQUIVALENCE_BY_PATH: mapping for unknown command path ${mappedPath}`);
    }
  }
  return failures;
}

const rawCommandSpecs: RawCommandSpec[] = [
  {
    path: ["doctor"],
    summary: "Verify environment, configuration, streams, and recovery semantics; with doctor fix, repair safe doctor issues.",
    effect: "read",
    input: {
      positionals: ["fix"],
      flags: [],
    },
    output: {
      documented: true,
      schema: "HealthCheckResult[]",
    },
    examples: ["doctor", "doctor fix"],
    usage: "doctor [fix]",
    arguments: [{
      name: "fix",
      summary: "Apply conservative repairs for doctor findings, including stream migrations, stale metadata, and stray sidequest worktree dirs.",
    }],
  },
  {
    path: ["repair"],
    summary: "Preview or execute a safe default-stream repair transaction.",
    effect: "local",
    input: {
      positionals: [],
      flags: [
        {
          name: "-n",
          type: "boolean",
          summary: "Preview the repair plan without opening a durable transaction.",
        },
        {
          name: "-p",
          type: "boolean",
          summary: "Publish the repaired tip after verification.",
        },
      ],
    },
    output: {
      documented: true,
      schema: "RepairPreviewResult | RepairExecutionResult",
    },
    examples: ["repair -n", "repair"],
  },
  {
    path: ["schema"],
    summary: "Emit the machine-readable command catalog.",
    effect: "read",
    input: {
      positionals: ["path"],
      flags: [
        {
          name: "-s",
          type: "boolean",
          summary: "Return only version, command count, and command paths.",
        },
      ],
    },
    output: {
      documented: true,
      schema: "CommandCatalog",
    },
    examples: ["schema", "schema doctor -s"],
    arguments: [{ name: "path", summary: "Optional command path to emit. Omit for the full catalog." }],
  },
  {
    path: ["update"],
    summary: "Self-update this soda checkout with git pull, npm install, and rebuild.",
    effect: "write",
    input: {
      positionals: [],
      flags: [],
    },
    output: {
      documented: true,
      schema: "UpdateResult",
    },
    examples: ["update"],
    description: "Self-update: git pull, npm install, and rebuild sd",
    arguments: [],
    labeledExamples: [{ label: "Self-update", command: "update", explanation: "Refresh the local checkout and rebuild soda." }],
    criticalCases: ["The update uses the current checkout and requires network access to the configured remote."],
    pitfalls: ["The update will not preserve uncommitted local changes that would be overwritten by the refresh."],
    seeAlso: [{ label: "status", command: "sd help status" }],
    exitCodes: [{ code: 0, summary: "Update completed successfully." }, { code: 1, summary: "The update failed." }],
  },
  { path: ["opened"], summary: "List opened files grouped by pending changelist.", effect: "read", input: { positionals: [{ name: "path", required: false }], flags: [{ name: "-c", type: "string", value: "<cl>", summary: "Filter CL." }, { name: "-a", type: "boolean", summary: "All CLs." }] }, output: { documented: true, schema: "{ changelists: { cl, description, files: { path, rev, action, type, chunks? }[], collapsedDirs?: { dir, count }[], blockedOperations: string[], reason?, markedAt? }[], conflicts: { path, cls }[] }" }, examples: ["opened", "opened -c fix-auth", "opened src/"], arguments: [{ name: "path", summary: "Optional subtree to scope to. Only opened files under this path are listed, and only that subtree is walked. Directories with more than 1024 opened files collapse to a single { dir, count } summary; drill in with `sd opened <dir>`." }] },
  { path: ["revert"], summary: "Discard pending changes for file(s) or revert a previously submitted change into a new pending CL.", effect: "local", input: { positionals: ["change|file"], flags: [{ name: "-c", type: "string", value: "<cl>", summary: "Filter CL." }, { name: "-a", type: "boolean", summary: "Revert all opened files." }, { name: "-f", type: "boolean", summary: "Force-resolve a case collision by rewriting HEAD to drop the colliding index entry." }] }, output: { documented: true, schema: "RevertedFile[] | [{ cl, revertOf, paths }]" }, examples: ["revert src/main.ts", "revert *.ts", "revert -a", "revert 1234.5"], arguments: [{ name: "change|file", summary: "Submitted change, opened file path, or opened-file selector (., dir/..., *, ?). A bare directory is rejected; use dir/... to select the opened files under it." }] },
  { path: ["add"], summary: "Open new files for add, including directory contents.", description: "Opens new files in the default changelist without staging the Git index. Directory paths include their contents recursively. Normal add respects Git ignore rules; -f includes ignored files only under the supplied paths. Existing changelist ownership is preserved. Use assign to move additions to another changelist.", usage: "add [-f] <paths...>", effect: "write", input: { positionals: [{ name: "paths", required: true }], flags: [{ name: "-f", type: "boolean", summary: "Include files excluded by Git ignore rules." }] }, output: { documented: true, schema: "{ path, action, cl }[]" }, examples: ["add new.txt", "add -f src/classifiers/mce/upstream"], arguments: [{ name: "paths", summary: "Literal file or directory paths, relative to the invocation directory, absolute, or depot paths. Directories recurse." }], gitEquivalence: [{ git: "git add -f -- <paths>", intent: "Include ignored new files under explicit file or directory paths.", coverage: "full", sd: "sd add -f <paths>" }] },
  { path: ["assign"], summary: "Move opened files between pending changelists.", effect: "local", input: { positionals: ["files"], flags: [{ name: "-c", type: "string", value: "<cl>", summary: "Target changelist." }, { name: "-d", type: "string", value: "<description>", summary: "Set or update the target changelist description when files are assigned." }] }, output: { documented: true, schema: "OpenedFile[]" }, examples: ["assign -c 1234.5 src/main.ts", "assign -c 1234.5 .", "assign -c 1234.5 src/..."], arguments: [{ name: "files", summary: "Opened file paths or selectors (., dir/..., *, ?). A bare directory is rejected; use dir/... to select the opened files under it." }] },
  { path: ["chunk"], summary: "Assign changed lines of a file to a changelist (file:start-end).", effect: "local", input: { positionals: ["spec"], flags: [{ name: "-c", type: "string", value: "<cl>", summary: "Target changelist." }, { name: "-d", type: "boolean", summary: "Unassign back to default." }] }, output: { documented: true, schema: "ChunkResult" },   examples: ["chunk -c fix-auth src/main.ts:10-14", "chunk -d src/main.ts:10-14"], arguments: [{ name: "spec", summary: "Changed-line range to assign, as file:start-end." }] },
  { path: ["chunks"], summary: "List the per-chunk ownership of opened text files.", effect: "read", input: { positionals: ["file"], flags: [] }, output: { documented: true, schema: "ChunkView[]" }, examples: ["chunks", "chunks .", "chunks src/...", "chunks src/main.ts"], arguments: [{ name: "file", summary: "Opened file path or selector (., dir/..., *, ?). A bare directory is rejected; use dir/... to select the opened files under it." }] },
  { path: ["conflicts"], summary: "List carried conflicts recorded by a stream pull.", effect: "read", input: { positionals: [], flags: [{ name: "-c", type: "boolean", summary: "List one record per conflict chunk (the per-chunk view)." }] }, output: { documented: true, schema: "{ path, cls, currentRef, otherRef, base, ours, theirs }[] (with -c adds chunk, ordinal, current, incoming, advice, status, accepted?)" }, examples: ["conflicts", "conflicts -c"] },
  { path: ["resolve"], summary: "Clear a carried conflict after reconciling the file.", effect: "local", input: { positionals: ["file"], flags: [{ name: "-a", type: "string", value: "<ref>", summary: "Accept one side of the conflict by ref (a stream, origin/<branch>, or 'base')." }, { name: "-c", type: "string", value: "<id>", summary: "Accept just one conflict chunk by id (from 'sd conflicts -c'); requires -a." }, { name: "-u", type: "boolean", summary: "Accept the current side of the conflict." }, { name: "-i", type: "boolean", summary: "Accept the incoming side of the conflict." }, { name: "-b", type: "boolean", summary: "Accept the base side of the conflict." }] }, output: { documented: true, schema: "ResolvedConflict[]" },   examples: ["resolve src/main.ts", "resolve src/main.ts -u", "resolve src/main.ts -c <id> -i"], arguments: [{ name: "file", summary: "Conflicted file path to mark resolved after reconciling it." }] },
  { path: ["continue"], summary: "Continue the active conflict transaction after conflicts are resolved.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: true, schema: "ContinueResult" }, examples: ["continue"] },
  { path: ["abort"], summary: "Abort the active conflict transaction and restore the pre-transaction worktree.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: true, schema: "AbortResult" }, examples: ["abort"] },
  { path: ["merge"], summary: "Merge a local stream into the current stream, or abort/continue an in-flight merge.", effect: "local", input: { positionals: ["stream"], flags: [{ name: "-f", type: "boolean", summary: "Force the merge even with opened files." }] }, output: { documented: true, schema: "MergeResult" }, examples: ["merge feature-x", "merge abort", "merge continue"], arguments: [{ name: "stream", summary: "Local stream to merge into the current stream." }] },
  { path: ["merge", "abort"], summary: "Abort an in-flight merge and restore the pre-merge state.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: true, schema: "MergeResult" }, examples: ["merge abort"] },
  { path: ["merge", "continue"], summary: "Finalize an in-flight merge once its conflicts are resolved.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: true, schema: "MergeResult" }, examples: ["merge continue"] },
  { path: ["stream"], summary: "List streams, or manage them with create/switch/delete/compact.", effect: "read", input: { positionals: [], flags: [] }, output: { documented: true, schema: "Stream[]" }, examples: ["stream"] },
  { path: ["stream", "create"], summary: "Create a named stream and switch onto it (fails if the stream already exists).", effect: "local", input: { positionals: ["name"], flags: [{ name: "-k", type: "boolean", summary: "Skip lifecycle hooks for this command." }] }, output: { documented: true, schema: "Stream" },   examples: ["stream create feature-x", "stream create feature-x -k"], arguments: [{ name: "name", summary: "New stream name. Fails if the stream already exists." }] },
  { path: ["stream", "switch"], summary: "Switch onto an existing named stream (fails if the stream is absent).", effect: "local", input: { positionals: ["name"], flags: [{ name: "-k", type: "boolean", summary: "Skip lifecycle hooks for this command." }] }, output: { documented: true, schema: "Stream" },   examples: ["stream switch feature-x", "stream switch default", "stream switch feature-x -k"], arguments: [{ name: "name", summary: "Existing stream to switch onto. Fails if the stream is absent." }] },
  { path: ["stream", "delete"], summary: "Delete a named stream, switching to default first when needed and restoring an unbound default bind.", effect: "local", input: { positionals: ["name"], flags: [{ name: "-k", type: "boolean", summary: "Skip lifecycle hooks for this command." }] }, output: { documented: true, schema: "Stream" },   examples: ["stream delete feature-x", "stream delete feature-x -k"], arguments: [{ name: "name", summary: "Named stream to delete." }] },
  { path: ["stream", "bind"], summary: "Persist the current stream remote bind without writing Git upstream.", effect: "local", input: { positionals: ["target"], flags: [] }, output: { documented: true, schema: "Stream" }, examples: ["stream bind origin/main", "stream bind origin/user/marcusm/foo"], arguments: [{ name: "target", summary: "Remote and branch as remote/branch. The first slash splits remote from branch." }] },
  { path: ["stream", "unbind"], summary: "On default, restore remoteBranch and reattach the recorded repository default. On a named stream, clear remoteBranch.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: true, schema: "Stream" }, examples: ["stream unbind"] },
  { path: ["stream", "compact"], summary: "Collapse unpushed commits on the current stream onto a verified base tip while keeping the tip tree.", effect: "local", input: { positionals: [],   flags: [{ name: "-n", type: "boolean", summary: "Preview without rewriting." }, { name: "-d", type: "string", value: "<text>", summary: "Required reason recorded in the replacement commit (omit only with -n)." }, { name: "-b", type: "string", value: "<rev>", summary: "Tip to collapse onto (default: upstream / lastPushedTip)." }, { name: "-t", type: "string", value: "<bytes>", summary: "Oversized blob scan threshold in bytes." }] }, output: { documented: true, schema: "StreamCompactResult" }, examples: ["stream compact -n", "stream compact -d 'drop oversized intermediate blobs' -b origin/main"] },
  { path: ["diff"], summary: "Diff opened files against have-revision.", effect: "read", input: { positionals: ["files"], flags: [{ name: "-c", type: "string", value: "<cl>", summary: "Filter pending CL or committed change." }, { name: "-s", type: "string", value: "<name>", summary: "Show the aggregate stream base-to-tip bundle as a read-only preview; use . for the current stream." }, { name: "-i", type: "string", value: "<rev>", summary: "Diff the committed range from this revision (read-only)." }, { name: "-t", type: "string", value: "<rev>", summary: "End revision for the -i range diff; defaults to HEAD." }, { name: "-p", type: "string", value: "<file>", summary: "Diff the contents of a DPK pack (read-only)." }] }, output: { documented: true, schema: "FileDiff[]" }, examples: ["diff", "diff .", "diff src/...", "diff -s feature-x", "diff -s .", "diff -i HEAD~3 -t HEAD", "diff -i main -t feature -- src/...", "diff -p change.dpk"], arguments: [{ name: "files", summary: "Opened file paths or selectors (., dir/..., *, ?). A bare directory is rejected; use dir/... to select the opened files under it." }] },
  { path: ["review"], summary: "Agent review control plane without launching UI.", description: "List/show sessions, post threaded notes, navigate live UI, and drain the pull-based thread inbox (inbox|note|navigate|claim|release|reply|resolve|abandon|mcp) under .sd/review/sessions. Threads hold ordered human/agent messages with status active|resolved|abandoned. Structure-first by default; does not open vdiff or tdiff. `review mcp` is a stdio MCP adapter over the same verbs; stdout is MCP JSON-RPC, not the soda envelope.", effect: "read", input: { positionals: [{ name: "op", required: false }, { name: "target", required: false }], flags: [{ name: "-f", type: "string", value: "<file>", summary: "show: limit structure; note/navigate: file path." }, { name: "-p", type: "boolean", summary: "show: include patch bodies when available." }, { name: "-s", type: "string", value: "<id>", summary: "Session id when the target positional is a thread or task id." }, { name: "-t", type: "string", value: "<state>", summary: "inbox: filter active|resolved|abandoned|waiting|claimed|idle|replied (comma-separated)." }, { name: "-m", type: "string", value: "<text>", summary: "note/release/reply/resolve/abandon message or reason." }, { name: "-r", type: "string", value: "<rev>", summary: "Fail when session rev does not match." }, { name: "-a", type: "string", value: "<name>", summary: "Actor label for note/navigate/claim/reply." }, { name: "-l", type: "string", value: "<line>", summary: "note/navigate: 1-based line (requires -f)." }, { name: "-k", type: "string", value: "<hunkId>", summary: "note/navigate: hunk id (requires -f)." }] }, output: { documented: true, schema: "ReviewResult" }, examples: ["review list", "review show", "review show <session>", "review inbox", "review note -m 'fix null guard' -f src/a.ts -l 12", "review note <thread> -s <session> -m 'follow-up'", "review navigate -f src/a.ts -l 12", "review claim", "review claim <thread> -s <id>", "review reply <thread> -m 'fixed'", "review resolve <thread>", "review abandon <thread> -m 'out of scope'", "review mcp"], arguments: [{ name: "op", summary: "list (default), show, inbox, note, navigate, claim, release, reply, resolve, abandon, or mcp." }, { name: "target", summary: "Session id for show/inbox/note/navigate, or thread id for note-append/claim/release/reply/resolve/abandon." }], labeledExamples: [{ label: "List sessions", command: "review list", explanation: "List live and suspended review sessions with liveness." }, { label: "Drain inbox", command: "review inbox -t waiting", explanation: "List threads that need an agent reply." }, { label: "Post note", command: "review note -m 'tighten guard' -f src/a.ts -l 12", explanation: "Create an active thread with the first human message." }, { label: "Continue thread", command: "review note <thread> -s <session> -m 'also cover empty string'", explanation: "Append a human message; reopens resolved/abandoned threads." }, { label: "Navigate live UI", command: "review navigate -f src/a.ts -l 12", explanation: "Point the live vdiff window at a file without hanging." }, { label: "Claim next", command: "review claim", explanation: "Claim the oldest waiting thread." }], criticalCases: ["Agents must use sd review for inspection and thread drain; do not launch interactive vdiff or tdiff just to read structure.", "Envelope command is always review.", "Conversation status is active|resolved|abandoned; claim is separate ownership on active threads.", "Claims have no auto-expiry; release, resolve, or abandon ends ownership.", "note creates or appends human messages; it does not claim work. Human notes on closed threads reopen them to active.", "navigate is capability-negotiated and never hangs waiting for UI apply.", "`review mcp` stdout is MCP JSON-RPC; do not wrap it in the soda envelope."], pitfalls: ["show/inbox/claim/note/navigate with no session fails when zero or many sessions exist; pass -s or the session id.", "release, reply, and note require -m.", "note/navigate -l and -k require -f.", "reply requires an active claimed thread.", "navigate is unavailable when the live surface does not advertise navigate (for example tdiff today)."] },
  { path: ["tdiff"], summary: "Review a diff synchronously in the terminal.", description: "Review captured, packed, or live diff sources in a synchronous terminal interface. Non-interactive output is deterministic and read-only.", effect: "local", input: { positionals: [{ name: "target", required: false }], flags: [{ name: "-c", type: "string", value: "<commit>", summary: "Show a committed change as a read-only bundle." }, { name: "-m", type: "string", value: "<count>", summary: "Max submitted commits to list in history mode; default 25." }, { name: "-s", type: "string", value: "<name>", summary: "Show the aggregate stream base-to-tip bundle; use . for the current stream." }, { name: "-p", type: "string", value: "<file>", summary: "Render captured sd diff JSON output." }, { name: "-i", type: "boolean", summary: "Read captured sd diff JSON output from stdin." }] }, output: { documented: true, schema: "TdiffResult" }, examples: ["tdiff", "tdiff .", "tdiff HEAD", "tdiff -s feature-x", "tdiff ...", "tdiff -p diff.json", "sd diff | sd tdiff -i"], arguments: [{ name: "target", summary: "Optional source target, or a .dpk file. Use ... for history mode." }], labeledExamples: [{ label: "Working tree", command: "tdiff", explanation: "Review the current working tree synchronously." }, { label: "Captured diff", command: "tdiff -p diff.json", explanation: "Review a captured diff without repository access." }], criticalCases: ["Non-TTY output is read-only text; mutation actions require an interactive terminal.", "A positional target cannot be combined with -s, -c, -i, or -p."], pitfalls: ["Press q or Escape to exit the interactive terminal view."] },
  { path: ["vdiff"], summary: "Open, serve, or write the standalone visual diff surface.", description: "Open, serve, or write the standalone visual diff surface. Use `sd vdiff ...` for the commit-history pane.", effect: "local", input: { positionals: [{ name: "target", required: false }], flags: [{ name: "-c", type: "string", value: "<commit>", summary: "Show a committed change as a read-only bundle." }, { name: "-m", type: "string", value: "<count>", summary: "Max submitted commits to list in the history pane; default 25." }, { name: "-s", type: "string", value: "<name>", summary: "Show the aggregate stream base-to-tip bundle as a read-only preview; use . for the current stream." }, { name: "-p", type: "string", value: "<file>", summary: "Render captured sd diff JSON output." }, { name: "-i", type: "boolean", summary: "Read captured sd diff JSON output from stdin." }, { name: "-o", type: "string", value: "<file>", summary: "Write a self-contained HTML artifact and exit." }, { name: "-w", type: "boolean", summary: "Serve the live visual diff without opening an app window." }] }, output: { documented: true, schema: "VdiffResult" }, examples: ["vdiff", "vdiff .", "vdiff feature-x", "vdiff HEAD", "vdiff -s feature-x", "vdiff ...", "vdiff ... -m 50", "vdiff -w", "vdiff -o vdiff.html", "vdiff -p diff.json -o vdiff.html", "sd diff | sd vdiff -i"], arguments: [{ name: "target", summary: "Optional source target. Use . for the current stream; bare targets try stream first, then commit-ish or pending changelist; ... shows the working tree with the commit-history pane." }], labeledExamples: [{ label: "Current stream", command: "vdiff .", explanation: "Preview the current stream." }, { label: "Named stream", command: "vdiff feature-x", explanation: "Try a stream first, then commit-ish or pending changelist." }, { label: "Force commit or changelist", command: "vdiff -c HEAD", explanation: "Bypass stream-first interpretation." }, { label: "Commit history", command: "vdiff ...", explanation: "Open the live viewer with a commit-history side pane; select a commit to view its diff." }], criticalCases: ["A positional target cannot be combined with -s, -c, -i, or -p; -s cannot be combined with -c.", "The commit-history pane is opened by the ... alias and is live-serve only, so it never appears in an -o snapshot. The ... alias forces the diff pane to the working tree and cannot be combined with -o."], pitfalls: ["Bare names prefer an existing stream. Use -c to force commit-ish or pending-changelist interpretation."] },
  { path: ["submit"], summary: "Submit a pending changelist as a git commit.", effect: "write", input: { positionals: [], flags: [{ name: "-c", type: "string", value: "<cl>", summary: "CL to submit." }, { name: "-d", type: "string", value: "<description>", summary: "Description override." }] }, output: { documented: true, schema: "SubmitResult" }, examples: ["submit -d 'fix'"] },
  { path: ["unsubmit"], summary: "Unsubmit the last local submit, or the complete verified unpublished range to the authoritative merge base.", usage: "unsubmit [-a] [-n]", description: "Without flags, moves the active attached branch or named Soda stream from HEAD to its sole parent and preserves the existing version-1 recovery transaction. With -a, freshly refreshes the active stream's authoritative upstream from its bound remote branch or attached branch upstream, derives its merge base with HEAD, then safely removes the complete unpublished range, including merge side parents. With -n, returns the same range validation and aggregate reopen plan without writing refs, recovery, transaction, pending, workspace, stream, or metadata state.", effect: "write", input: { positionals: [], flags: [{ name: "-a", type: "boolean", summary: "Unsubmit the complete verified unpublished range to the derived authoritative merge base; no positional base or long alias is accepted." }, { name: "-n", type: "boolean", summary: "Preview range validation and aggregate reopening without changing state." }] }, output: { documented: true, schema: "{ operationId, parent?, oldTip, newTip, changelist, recoveryRef, reopened: { add, edit, delete, total } } | { operationId, mode: 'range', dryRun, base, oldTip, newTip, removedCommits, changelist, recoveryRef, reopened: { add, edit, delete, total } }" }, examples: ["unsubmit", "unsubmit -a", "unsubmit -a -n"], criticalCases: ["Plain unsubmit refuses root and merge tips and keeps its version-1 transaction and runtime result shape.", "Range unsubmit requires a clean workspace and current stream identity, refreshes the authoritative upstream, derives its merge base with HEAD without accepting a caller-selected base, and refuses if either tip is unreadable, no common ancestor exists, or HEAD has no unpublished commits after that base.", "Range publication checks cover every removed commit against the freshly fetched authoritative tip, recorded publication anchors, and all remote-tracking refs; positive reachability and unknown checks are refused with no override.", "Range expected paths come from the aggregate base-to-tip tree delta, so merge side changes are preserved in one changelist and an empty aggregate delta creates no changelist.", "Recovery uses the existing durable transaction phases; rerun sd unsubmit to resume an incomplete operation."], pitfalls: ["Use sd revert -c <cl> -a to discard the reopened changelist after review."] },
  { path: ["reword"], summary: "Reword a pending changelist description or rewrite the current HEAD commit.", effect: "write", input: { positionals: ["commit-ish"], flags: [{ name: "-c", type: "string", value: "<cl>", summary: "Reword a pending changelist instead of a commit." }, { name: "-d", type: "string", value: "<description>", summary: "New description." }] }, output: { documented: true, schema: "RewordResult" },   examples: ["reword -c default -d 'fix'", "reword HEAD -d 'fix'"], arguments: [{ name: "commit-ish", summary: "Commit to rewrite. Omit for HEAD, or pass -c to reword a pending changelist instead." }] },
  { path: ["undo"], summary: "Undo a specific undoable sd operation in this workspace by event ID.", effect: "local", input: { positionals: ["eventId"], flags: [{ name: "-n", type: "boolean", summary: "Preview the targeted undo event without restoring state." }] }, output: { documented: true, schema: "{ eventId, command, status, worktree, dryRun, stashedWorkspaceChanges, wouldStashWorkspaceChanges, redoneBy }" },   examples: ["undo evt-123", "undo evt-123 -n"], arguments: [{ name: "eventId", summary: "Undoable journal event ID to restore from." }] },
  { path: ["redo"], summary: "Redo a specific operation undone by sd undo by event ID.", effect: "local", input: { positionals: ["eventId"], flags: [{ name: "-n", type: "boolean", summary: "Preview the targeted redo event without restoring state." }] }, output: { documented: true, schema: "{ eventId, command, status, worktree, dryRun, restoredWorkspaceChanges, wouldStashWorkspaceChanges, undoneBy }" },   examples: ["redo evt-123", "redo evt-123 -n"], arguments: [{ name: "eventId", summary: "Journal event ID previously undone by `sd undo`." }] },
  { path: ["pull"], summary: "Reconcile the current stream inbound without publishing; argumentless bound-stream pulls use only the existing source branch, while an explicit target pulls the exact recorded PR target from the bound remote and preserves the binding.", effect: "network", input: { positionals: ["remote-branch"],   flags: [{ name: "-r", type: "string", value: "<remote>", summary: "Remote to reconcile against (default: origin)." }, { name: "-n", type: "boolean", summary: "Preview." }, { name: "-f", type: "boolean", summary: "Force overwrite of local changes." }, { name: "-e", type: "boolean", summary: "Update remote-tracking refs only; leave HEAD and the worktree untouched." }, { name: "-k", type: "boolean", summary: "Skip lifecycle hooks for this command." }] }, output: { documented: true, schema: "ReconcileResult" }, examples: ["pull", "pull main", "pull review", "pull -r upstream", "pull -n", "pull -e", "pull -k"], description: "Pull the current stream inbound without publishing. Completed pulls that integrate commits report pulled, the number of incoming commits, excluding locally created merge commits and replayed local commits. An argumentless pull on any bound named stream uses only its existing source branch, whether the stream is current in the main worktree or a sidequest. Pulling the recorded PR target is explicit: `sd pull <target>` pulls exactly that target from the bound remote and preserves the stream binding. A fast-forward may report target-contained; a clean divergence finalizes immediately as a local two-parent merge and leaves no transaction-owned files opened. Only conflicts require resolve and continue. Another branch or remote is rejected before any fetch. On the reserved default stream, omit the branch: argumentless `sd pull` uses the soda bind, and `sd pull <branch>` refuses and points at `sd stream bind`.", labeledExamples: [{ label: "Bound branch", command: "pull", explanation: "Pull the named stream's existing bound source branch without arguments." }, { label: "Recorded PR target", command: "pull main", explanation: "Explicitly pull exactly the recorded PR target from the bound remote; another branch or remote is rejected before fetch." }], criticalCases: ["Argumentless pull on a bound named stream uses only the existing source branch.", "A recorded-target fast-forward reports target-contained; a clean divergence finalizes locally without publishing, and only conflicts leave a transaction for continue.", "The stream binding is preserved, and other branches or remotes are rejected before fetch so a named stream cannot be silently retargeted."],   pitfalls: ["Do not use another branch or remote to retarget a bound named stream; pull rejects it before fetch.", "On the reserved default stream, do not pass a branch; use sd stream bind then argumentless sd pull."], arguments: [{ name: "remote-branch", summary: "Optional branch to pull. Omit for the bound source branch; pass the recorded PR target to pull that target from the bound remote." }] },
  { path: ["push"], summary: "Publish the current stream, using a protected lease when a published stream was rewritten; for sidequest streams, `sd push -t <target>` records explicit target provenance, while omitting `-t` preserves an existing recorded target or falls back to the repository default when none exists, and `sd push <branch>` explicitly establishes or changes the stream binding before argumentless `sd push` publishes from it.", effect: "network", input: { positionals: ["remote-branch"],   flags: [{ name: "-r", type: "string", value: "<remote>", summary: "Remote to publish to (default: origin)." }, { name: "-t", type: "string", value: "<branch>", summary: "Explicit publication target; omitting it preserves an existing recorded target, or uses the repository default with repo-default provenance when no target is recorded." }, { name: "-n", type: "boolean", summary: "Preview." }] }, output: { documented: true, schema: "PushResult" }, examples: ["push", "push review", "push review -t main", "push -r upstream"], description: "Completed pushes report pushed, the number of commits added to the target branch, or zero when it is already current. The default stream reads the remote tip without fetching; named streams reuse their fetched tip. Push publishes a sidequest stream through its binding: `sd push <branch>` explicitly establishes or changes the stream binding, while argumentless `sd push` publishes using the stored branch and remote binding. `sd push -t <target>` records explicit target provenance in the existing PR metadata fields. When `-t` is omitted, push preserves an existing recorded target; only a stream with no recorded target falls back to the repository default and records repo-default provenance. Push branch and remote arguments follow push binding/publication rules; the sidequest safeguard that rejects alternate branches or remotes applies to pull before fetch, not to push. On the reserved default stream, `sd push <branch>` refuses; bind with `sd stream bind origin/<branch>` then run argumentless `sd push`.", labeledExamples: [{ label: "Explicit branch binding", command: "push review", explanation: "Explicitly establish or change a sidequest stream's binding to the review branch." }, { label: "Explicit target", command: "push review -t main", explanation: "Publish with an explicit target and record its target provenance in the existing PR metadata fields." }, { label: "Argumentless publication", command: "push", explanation: "Publish the sidequest stream using its stored branch and remote binding without arguments." }], criticalCases: ["Use `sd push <branch>` to explicitly establish or change a sidequest stream's branch binding.", "An explicit `-t` records explicit provenance. Omitting `-t` preserves an existing recorded target; with no recorded target, push uses the repository default and records repo-default provenance.", "Argumentless publication uses the stored branch and remote binding.", "The sidequest rejection of alternate branches or remotes is a pull safeguard before fetch, not a categorical push rejection."],   pitfalls: ["Use `sd push <branch>` when deliberately establishing or changing a sidequest binding; then use argumentless `sd push` to publish from the stored binding.", "On the reserved default stream, `sd push <branch>` refuses; bind with `sd stream bind origin/<branch>` then run argumentless `sd push`."], arguments: [{ name: "remote-branch", summary: "Optional branch to bind and publish. Omit to publish from the stored binding." }] },
  { path: ["clean"], summary: "Remove untracked files from the working tree, snapshotting a recovery archive first.", effect: "write", input: { positionals: [], flags: [{ name: "-n", type: "boolean", summary: "Preview the files that would be removed and the recovery path; delete nothing." }, { name: "-x", type: "boolean", summary: "Also remove ignored files." }] }, output: { documented: true, schema: "{ op, dryRun, includeIgnored, planned, removed, recovery, count }" }, examples: ["clean -n", "clean", "clean -x"] },
  {
    path: ["status"],
    summary: "Fast local snapshot: branch, changelists, opened files, conflicts, and freshness tokens.",
    effect: "read",
    input: { positionals: [], flags: [{ name: "-s", type: "boolean", summary: "Return only data.summary; omit the per-file, conflicts, caseCollisions, and diagnostics arrays." }] },
    output: {
      documented: true,
      schema:
        "{ summary: { repoRoot, worktree, branch, stream, defaultBranch, identity, streamIdentity, streamDiagnostics, attachedRef, remoteBranch, head, upstream, remoteUrl, repository, mainRepo: { root, name, repository, remoteUrl }, ahead, behind, clean, changelists, defaultOpened, opened, added, changed, deleted, conflicts, shelves, blockedSubmit, snapshotToken, sodaStateToken, sidequestState?, sidequestName?, mergeCommit?, mergedCommit?, reclaimHint? } | orphaned-sidequest husk: { repoRoot, worktree, initialized, terminal, clean, head, sidequestState: 'orphaned', sidequestOutcome: 'finished'|'abandoned', sidequestName, sidequestStream, sidequestOriginStream, mainRepo: { root, name, repository, remoteUrl }, ahead, behind, clean, sidequestBase?, sidequestOwner?, mergeCommit?, mergedCommit?, reclaimHint }, files: { cl, action, path, type, auto }[], conflicts: { path, cls }[] } (with -s only { summary } is returned; the files, conflicts, caseCollisions, and diagnostics arrays are omitted)",
    },
    examples: ["status"],
    description: "Fast local snapshot: branch, changelists, opened files, conflicts, and freshness tokens",
    arguments: [],
    labeledExamples: [{ label: "Snapshot", command: "status", explanation: "Print the current workspace snapshot." }],
    criticalCases: ["The snapshot includes pending sidequest state and may be incomplete if the repository is in a conflicted merge."],
    pitfalls: ["The status output is a snapshot, not a live stream of changes."],
    seeAlso: [{ label: "sidequest", command: "sd help sidequest" }, { label: "update", command: "sd help update" }],
    exitCodes: [{ code: 0, summary: "Status snapshot generated successfully." }, { code: 1, summary: "Status failed." }],
  },
  { path: ["config"], summary: "Get, set, list, migrate, and manage repo-default soda configuration.", effect: "local", input: { positionals: ["op", "args"], flags: [{ name: "-p", type: "boolean", summary: "Use the user profile config (~/.sd/config.json)." }, { name: "-e", type: "boolean", summary: "Use the current workspace config (<repo>/.sd/config.json)." }, { name: "-g", type: "boolean", summary: "Include the source scope and file for values." }, { name: "-n", type: "boolean", summary: "Preview config repo-defaults apply without writing workspace config." }] }, output: { documented: true, schema: "ConfigEntry[]" },   examples: ["config list -g", "config get user.name", "config get sidequest.enabled", "config set sidequest.enabled false", "config set pack.client SODA-CLIENT", "config repo-defaults set -p https://dev.azure.com/office/ISS/_git/augloop-workflows sidequest.setup off", "config repo-defaults list -p", "config repo-defaults apply -n", "config migrate -p", "config path"], arguments: [{ name: "op", summary: "Config verb such as get, set, list, path, migrate, or repo-defaults." }, { name: "args", summary: "Keys, values, or nested repo-defaults arguments for the chosen verb." }] },
  { path: ["journal"], summary: "Inspect, export, or import the local journal operation history.", effect: "read", input: { positionals: ["op|eventId"], flags: [{ name: "-m", type: "string", value: "<n>", summary: "Maximum operations for list/undoable/redoable (default: 50)." }, { name: "-s", type: "string", value: "<iso>", summary: "Filter records at or after an ISO timestamp." }, { name: "-c", type: "string", value: "<name>", summary: "Filter by command name." }, { name: "-t", type: "string", value: "<ok|error>", summary: "Filter by end status: ok or error." }, { name: "-o", type: "string", value: "<file>", summary: "Export the journal archive." }, { name: "-i", type: "string", value: "<file>", summary: "Import the journal archive." }] }, output: { documented: true, schema: "list/undoable/redoable: { count, operations: { eventId, command, argv, worktree, status, recordedAt, startedAt, endedAt, exitCode, durationMs, errorMessage?, recovery?, undoable, undoReason?, redoable }[] }; detail: { eventId, operation } ; export: { file, entries, records }; import: { importedDir, entries, records }" },   examples: ["journal", "journal 123", "journal undoable", "journal redoable", "journal export -o journal.zip", "journal import -i journal.zip"], arguments: [{ name: "op|eventId", summary: "Journal verb (list, undoable, redoable, export, import) or a specific event ID. Omit for list." }] },
  { path: ["init"], summary: "Initialize a git repository in the target directory.", effect: "write", input: { positionals: ["path"], flags: [] }, output: { documented: true, schema: "{ repoRoot, branch }" },   examples: ["init", "init ./repo"], arguments: [{ name: "path", summary: "Directory to initialize. Omit for the current directory." }] },
  { path: ["connect"], summary: "Connect an existing repository to a local or bare remote.", effect: "network", input: { positionals: ["remote", "path"], flags: [] }, output: { documented: true, schema: "{ repoRoot, remoteUrl, remote, branch }" },   examples: ["connect ./remote.git", "connect ./remote.git ./repo"], arguments: [{ name: "remote", summary: "Local or bare remote to connect." }, { name: "path", summary: "Optional repository path. Omit for the current repository." }] },
  { path: ["clone"], summary: "Clone a local or bare remote into a new working repository.", effect: "network", input: { positionals: ["remote", "path"], flags: [] }, output: { documented: true, schema: "{ repoRoot, remoteUrl, remote, branch }" }, examples: ["clone ./remote.git", "clone ./remote.git ./repo"], usage: "clone <remote> [path]", arguments: [{ name: "remote", summary: "Remote repository to clone." }, { name: "path", summary: "Optional destination path for the clone." }] },
  { path: ["sync"], summary: "Reconcile inbound and publish the current stream (pull then push); a bound named stream syncs the same way from any worktree, using its stored branch and remote, and conflict continuation publishes there.", effect: "network", input: { positionals: [], flags: [{ name: "-r", type: "string", value: "<remote>", summary: "Remote to reconcile against (default: origin)." }, { name: "-f", type: "boolean", summary: "Force." }, { name: "-n", type: "boolean", summary: "Preview." }, { name: "-k", type: "boolean", summary: "Skip lifecycle hooks for this command." }] }, output: { documented: true, schema: "ReconcileResult" }, examples: ["sync", "sync -n", "sync -k"], description: "Run the ordinary pull then push workflow. Completed sync results report numeric pulled and pushed commit counts, including zero when nothing moved. pushed is a count, not the former boolean. Incoming counts exclude locally created merge commits; outgoing counts include merge commits that were published. A bound named stream, whether it is current in the main worktree or inside a PR-backed sidequest, pulls and then pushes on its stored branch and remote; after conflicts are resolved, `sd continue` completes the pull and publishes the result on that stored branch and remote. An unbound named stream is refused until it is bound with `sd push <branch>`.", criticalCases: ["Sync performs pull then push for a bound named stream from any worktree, including the main worktree.", "If conflicts occur, resolve them and continue; continuation publishes on the stored branch and remote.", "Bound named-stream sync keeps the stored binding for both pull and push."], },
  { path: ["rewind"], summary: "Rewind tracked file selectors to a past revision (HEAD unmoved).", effect: "local", input: { positionals: ["path@rev"], flags: [{ name: "-n", type: "boolean", summary: "Preview." }, { name: "-f", type: "boolean", summary: "Rewind even when the file is opened." }] }, output: { documented: true, schema: "RewindResult" },   examples: ["rewind src/main.ts@1a2b3c4", "rewind README.md@2025/01/01", "rewind -n src/...@HEAD"], arguments: [{ name: "path@rev", summary: "Tracked file selector plus revision, as path@rev. HEAD stays unmoved." }] },
  { path: ["change"], summary: "Create, delete, or protect/unprotect a named pending CL.", effect: "local", input: { positionals: ["cl"], flags: [{ name: "-b", type: "string", value: "<cl>", summary: "Mark a pending CL as protected from submit." }, { name: "-a", type: "string", value: "<cl>", summary: "Remove submit protection from a pending CL." }, { name: "-d", type: "string", value: "<reason>", summary: "Optional reason for submit protection." }] }, arguments: [{ name: "cl", summary: "Pending changelist to create or address. Omit to use the default CL with -b/-a." }], output: { documented: true, schema: "ChangeResult" }, examples: ["change fix-auth (create named CL)", "change delete 1234.5 (delete CL)", "change -b fix-auth -d 'wip'", "change -a fix-auth"] },
  { path: ["change", "delete"], summary: "Delete the specified pending changelist.", effect: "local", input: { positionals: ["cl"], flags: [] }, output: { documented: true, schema: "ChangeResult" }, examples: ["change delete 1234.5"], arguments: [{ name: "cl", summary: "Pending changelist to delete." }] },
  { path: ["files"], summary: "List tracked files matching pattern(s).", effect: "read", input: { positionals: ["patterns"], flags: [] }, output: { documented: true, schema: "FileEntry[]" },   examples: ["files .", "files src/...", "files README.md", "files ...@HEAD~1"], arguments: [{ name: "patterns", summary: "One or more depot path patterns to list." }] },
  { path: ["print"], summary: "Print file contents at revision.", effect: "read", input: { positionals: ["files"], flags: [{ name: "-q", type: "boolean", summary: "Quiet header." }] }, output: { documented: true, schema: "FileContent" },   examples: ["print src/main.ts", "print -q src/...", "print src/main.ts@HEAD~1"], arguments: [{ name: "files", summary: "File paths to print. Append @rev to print a specific revision." }] },
  { path: ["materialize"], summary: "Return base (HEAD) and changelist-owned post-image content for one file, with split-file ownership reconstructed.", effect: "read", input: { positionals: ["path"], flags: [{ name: "-c", type: "string", value: "<cl>", summary: "Changelist that owns the file (default: default)." }] }, output: { documented: true, schema: "MaterializedFile" },   examples: ["materialize src/main.ts -c default", "materialize src/main.ts -c feat"], arguments: [{ name: "path", summary: "File path whose base and changelist-owned post-image to return." }] },
  { path: ["describe"], summary: "Describe changelist(s).", effect: "read", input: { positionals: ["cls"], flags: [] }, output: { documented: true, schema: "ChangeDescription[]" },   examples: ["describe 1234.5"], arguments: [{ name: "cls", summary: "One or more changelists or revisions to describe." }] },
  { path: ["annotate"], summary: "Per-line blame for a file, attributing each line to the commit that last changed it.", effect: "read", input: { positionals: ["path"], flags: [] }, output: { documented: true, schema: "{ line, sha, author, email, date, summary }[]" },   examples: ["annotate src/main.ts", "annotate src/main.ts@HEAD~1"], arguments: [{ name: "path", summary: "File to blame. Append @rev to blame a specific revision." }] },
  { path: ["history"], summary: "Consolidated code history: streams plus a bounded submitted tail.", effect: "read", input: { positionals: [], flags: [{ name: "-m", type: "string", value: "<count>", summary: "Max submitted changes." }] }, output: { documented: true, schema: "{ streams: { name, current, ahead, remote?, remoteBranch?, commits: { sha, subject }[] }[], submitted: { cl, date, user, description }[] }" }, examples: ["history", "history -m 10"] },
  { path: ["filelog"], summary: "Show revision history for file(s).", effect: "read", input: { positionals: ["files"], flags: [{ name: "-m", type: "string", value: "<count>", summary: "Max per file." }, { name: "-s", type: "string", value: "<text>", summary: "Show revisions where the literal text occurrence count changes." }, { name: "-l", type: "string", value: "<start,end>", summary: "Trace an evolving one-based inclusive line range in one tracked file." }] }, output: { documented: true, schema: "{ files: { path, revisions: { cl, date, description }[] }[] } | { file: { path, startCl, range: { start, end }, revisions: { cl, parents, date, description, diff }[] } }" },   examples: ["filelog src/main.ts", "filelog -s needle src/main.ts", "filelog -l 10,20 src/main.ts", "filelog src/..."], arguments: [{ name: "files", summary: "File paths whose revision history to show; -l requires exactly one literal tracked file." }] },
  { path: ["shelf"], summary: "Save, restore, list, show, or delete shelf archives. shelf save consumes a pending CL and mints a shelf id; show, restore, and delete address that id. Omitted CL/id operands use unambiguous smart defaults.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: true, schema: "ShelfResult" }, examples: ["shelf save", "shelf save 1234.5", "shelf list", "shelf show", "shelf show s-abcdef0123", "shelf restore", "shelf restore s-abcdef0123 -c review", "shelf delete s-abcdef0123"] },
  { path: ["shelf", "save"], summary: "Save the opened files in a pending CL as a shelf, consuming the CL and minting a shelf id. Omitted cl uses the non-empty default CL, else the sole non-empty pending CL.", effect: "local", input: { positionals: ["cl"], flags: [] }, output: { documented: true, schema: "[{ action, id, sourceCl, fileCount, inferred }]" },   examples: ["shelf save", "shelf save 1234.5", "shelf save default"], arguments: [{ name: "cl", summary: "Pending changelist to shelf. Omit for the non-empty default CL, else the sole non-empty pending CL." }] },
  { path: ["shelf", "list"], summary: "List existing shelves.", effect: "read", input: { positionals: [], flags: [] }, output: { documented: true, schema: "[{ id, sourceCl, fileCount, description }]" }, examples: ["shelf list"] },
  { path: ["shelf", "show"], summary: "Show the files captured by a shelf. Omitted id uses the sole shelf when exactly one exists.", effect: "read", input: { positionals: ["id"], flags: [] }, output: { documented: true, schema: "[{ id, sourceCl, path, action, type, inferred }]" },   examples: ["shelf show", "shelf show s-abcdef0123"], arguments: [{ name: "id", summary: "Shelf id to show. Omit when exactly one shelf exists." }] },
  { path: ["shelf", "restore"], summary: "Restore a shelf into a pending CL by 3-way merging shelved WIP onto current HEAD, consuming the shelf unless -k is passed. Omitted id uses the sole shelf when exactly one exists.", effect: "local", input: { positionals: ["id"],   flags: [{ name: "-c", type: "string", value: "<cl>", summary: "Target changelist (default: default)." }, { name: "-k", type: "boolean", summary: "Keep the shelf after restoring instead of consuming it." }, { name: "-f", type: "boolean", summary: "Take shelved WIP whole-file instead of 3-way merging onto current HEAD." }, { name: "-n", type: "boolean", summary: "Preview the restore merge plan without changing the workspace." }, { name: "-d", type: "string", value: "<text>", summary: "Describe the planned restore actions; requires -n." }] }, output: { documented: true, schema: "[{ path, action, cl, id, inferred }] | [{ dryRun, plan, conflictCount, inferred, ... }]" },   examples: ["shelf restore", "shelf restore s-abcdef0123", "shelf restore s-abcdef0123 -c review", "shelf restore s-abcdef0123 -k", "shelf restore s-abcdef0123 -n -d 'show plan'", "shelf restore s-abcdef0123 -f"], arguments: [{ name: "id", summary: "Shelf id to restore. Omit when exactly one shelf exists." }] },
  { path: ["shelf", "delete"], summary: "Delete a shelf archive.", effect: "local", input: { positionals: ["id"], flags: [] }, output: { documented: true, schema: "[{ id, sourceCl, deleted }]" },   examples: ["shelf delete s-abcdef0123"], arguments: [{ name: "id", summary: "Shelf id to delete." }] },
  { path: ["label"], summary: "Create or delete a label (git tag).", effect: "local", input: { positionals: ["name"], flags: [{ name: "-d", type: "string", value: "<msg>", summary: "Annotated message." }] }, output: { documented: true, schema: "LabelResult" }, examples: ["label release-2024-q1", "label -d 'GA' release-2024-q1", "label delete release-2024-q1"], arguments: [{ name: "name", summary: "Label name to create at HEAD. Required unless using `sd label delete`." }] },
  { path: ["label", "delete"], summary: "Delete a label (git tag).", effect: "local", input: { positionals: ["name"], flags: [] }, output: { documented: true, schema: "LabelResult" }, examples: ["label delete release-2024-q1"], arguments: [{ name: "name", summary: "Label name to delete." }] },
  { path: ["labels"], summary: "List labels (git tags).", effect: "read", input: { positionals: ["pattern"], flags: [] }, output: { documented: true, schema: "LabelRef[]" },   examples: ["labels", "labels release-*"], arguments: [{ name: "pattern", summary: "Optional substring or glob to filter listed labels." }] },
  { path: ["pack"], summary: "Pack a changelist or captured diff into a portable .dpk archive. Omitted change uses the non-empty default CL, else the sole non-empty pending CL. Use -a to combine all pending changelists without changing source ownership.", effect: "local", input: { positionals: ["change"], flags: [{ name: "-a", type: "boolean", summary: "Pack all pending changelists into one archive. Cannot combine with change, -p, -i, or -v." }, { name: "-o", type: "string", value: "<file>", summary: "Output .dpk path (default: <cl>.dpk, or all.dpk with -a)." }, { name: "-p", type: "string", value: "<file>", summary: "Pack captured sd diff JSON output." }, { name: "-i", type: "string", value: "<file>", summary: "Inspect a .dpk archive." }, { name: "-v", type: "string", value: "<file>", summary: "Verify a .dpk archive." }] }, output: { documented: true, schema: "[{ cl?, file, fileCount?, paths?, inferred?, kind?, summary? }]" },   examples: ["pack", "pack -a -o all.dpk", "pack 1234.5", "pack default -o my.dpk", "pack -p diff.json -o review.dpk", "pack -i my.dpk", "pack -v my.dpk"], arguments: [{ name: "change", summary: "Changelist to pack. Omit for the non-empty default CL, else the sole non-empty pending CL. With -a, omit change to pack their union." }] },
  { path: ["apply"], summary: "Apply a .dpk archive into a new pending changelist.", effect: "write", input: { positionals: ["file"], flags: [{ name: "-f", type: "boolean", summary: "Bypass base-revision mismatch and overwrite working files." }, { name: "-c", type: "string", value: "<cl>", summary: "Apply into existing/named pending CL (default: mint new)." }, { name: "-n", type: "boolean", summary: "Preview the apply plan without changing the workspace." }, { name: "-d", type: "string", value: "<text>", summary: "Describe the planned apply actions; requires -n." }] }, output: { documented: true, schema: "[{ cl, changelist?, fileCount, paths, provenance, dryRun?, explain?, plan?, reason? }]" },   examples: ["apply my.dpk", "apply -f my.dpk", "apply -c default my.dpk", "apply -c a1b2.3 my.dpk", "apply -n -d 'show plan' my.dpk"], arguments: [{ name: "file", summary: ".dpk archive to apply into a pending changelist." }] },
  { path: ["recovery"], summary: "Inspect, export, import, repair stale checkout metadata, or adopt interrupted ownership metadata.", effect: "local", input: { positionals: ["op"], flags: [{ name: "-o", type: "string", value: "<file>", summary: "Export output state archive path." }, { name: "-i", type: "string", value: "<file>", summary: "Import input state archive path." }] }, output: { documented: true, schema: "scan: { sidequests, shelves, carryJournals, staleCheckouts, lockCompromises, unsubmits, ownershipOperations, count }; export: { file, workspaceFiles, sidequests }; import: { workspaceFiles, worktreeFiles, sidequests }; fix: { op, worktree, refreshed, from?, to?, action }; adopt: { status, operationId, archive, pendingDrifted, files, wholeFileAssignmentCommands, componentAssignmentGuidance }" }, examples: ["recovery scan", "recovery export -o soda-state.zip", "recovery import -i soda-state.zip", "recovery fix", "recovery adopt <operationId>"], arguments: [{ name: "op", summary: "Recovery verb: scan, export, import, fix, or adopt. Omit for scan." }] },
  { path: ["recovery", "adopt"], summary: "Preserve current work in a verified archive and adopt an interrupted ownership operation without replaying it.", effect: "local", input: { positionals: ["operationId"], flags: [] }, output: { documented: true, schema: "{ status: 'adopted', operationId, archive, pendingDrifted, files, wholeFileAssignmentCommands, componentAssignmentGuidance }" }, examples: ["recovery adopt <operationId>"], arguments: [{ name: "operationId", summary: "Recorded ownership operation ID reported by recovery scan." }], criticalCases: ["Adoption never writes worktree bytes, the Git index, or refs.", "The verified recovery archive preserves the original transition evidence and current affected worktree images.", "Resolve an adopted unresolved-file checkpoint by explicit whole-file assignment."] },
  { path: ["report"], summary: "Create or inspect a diagnostic report bundle.", effect: "read", input: { positionals: ["op", { name: "zip", required: false }], flags: [] }, output: { documented: true, schema: "ReportResult" },   examples: ["report create", "report inspect report.zip"], arguments: [{ name: "op", summary: "Report verb: create or inspect." }, { name: "zip", summary: "Report archive path. Required for inspect." }] },
  { path: ["report", "create"], summary: "Create a diagnostic report zip in the system temp directory.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: true, schema: "ReportResult" }, examples: ["report create"] },
  { path: ["report", "inspect"], summary: "Inspect a bundled report archive from a provided zip path.", effect: "read", input: { positionals: ["zip"], flags: [] }, output: { documented: true, schema: "ReportInspectResult" },   examples: ["report inspect report.zip"], arguments: [{ name: "zip", summary: "Report archive path to inspect." }] },
  { path: ["help"], summary: "Show help for a command or topic.", effect: "read", input: { positionals: ["topic"], flags: [] }, output: { documented: false },   examples: ["help edit"], arguments: [{ name: "topic", summary: "Command to document. Omit for the top-level command list." }] },
  {
    path: ["sidequest"],
    summary: "Start, list, diagnose, recover, finish, refresh, status, inspect, review, or close sidequests; abandon or locate a sidequest (a disposable local worktree bound to a stream; ordinary `sd pull`, `sd push`, and `sd sync` use its binding, argumentless pull uses only the existing bound branch, explicit pull of the recorded PR target uses the bound remote, `sd push <branch>` establishes or changes binding, and argumentless push transitions it to published). Finish integrates an unpublished sidequest locally; close retires a published sidequest after review.",
    effect: "local",
    input: {
      positionals: ["op", "name"],
      flags: [
        { name: "-r", type: "string", value: "<dir>", summary: "Directory to create the sidequest worktree under (default: config sidequest.root, else the global ~/.sd/sidequests dir)." },
        { name: "-o", type: "string", value: "<id>", summary: "Start: assign an owner id to the sidequest. List: filter sidequests by owner. Abandon/Finish: target only sidequests owned by this id." },
        { name: "-m", type: "string", value: "<key=value>", summary: "Start: set an opaque string metadata pair (repeatable). soda stores and bounds pairs only; it does not interpret keys." },
        { name: "-p", type: "string", value: "<key=value>", summary: "Metadata: set an opaque pair (repeatable)." },
        { name: "-u", type: "string", value: "<key>", summary: "Metadata: remove a key (repeatable)." },
        { name: "-i", type: "string", value: "<key=value>", summary: "Metadata: CAS gate; each pair must already equal the current bag value." },
        { name: "-x", type: "boolean", summary: "Metadata: remove the entire opaque bag." },
        { name: "-s", type: "string", value: "<mode>", summary: "Start: dependency bootstrap mode (auto|install|off); default from config sidequest.setup." },
        { name: "-e", type: "string", value: "<stream>", summary: "Start: create the sidequest from an existing PR-bound stream instead of forking a new child stream." },
        { name: "-z", type: "string", value: "<paths...>", summary: "Start: create a sparse worktree with the given in-cone paths; overrides sidequest.sparse." },
        { name: "-t", type: "string", value: "<tip>", summary: "Recover a sidequest stream/worktree to a known-good commit." },
        { name: "-a", type: "boolean", summary: "Finish: fold every sidequest in this repo in one batch." },
        { name: "-d", type: "string", value: "<text>", summary: "Finish: authored description used as the merge subject and body. Refused with a batch finish." },
        { name: "-n", type: "boolean", summary: "Finish: report the plan without mutating." },
        { name: "-f", type: "boolean", summary: "Force abandon even if the sidequest has uncommitted work." },
      ],
    },
    output: {
      documented: true,
      schema: "When sidequest.enabled=false, read and cleanup results add enabled:false and blocked mutations return detail.enabled=false. list: [{ name, path, stream, originStream, state, mergedCommit, tip, originAhead, owner, lastActivity, repoRoot, scope, metadata }]; metadata: [{ name, status: 'updated', metadata }]; diagnose: [{ name, stream, state, path, worktreeExists, repoRoot, originRef, baseSha, streamTip, originTip, mergeBase, staleBase, originAhead, lastPullEventId, lastPullAt, recommendation }]; recover: [{ status, name, stream, tip, baseSha, path }]; start: [{ name, path, stream, originStream, base, status, bootstrapStatus, bootstrapManager, bootstrapCommand, bootstrapReason, bootstrapHint, bootstrapNodeWarning }]; history: [{ mergeCommit, name, base, tip, stream, originStream?, originRef?, reviewCommands }[]]; inspect: [{ mergeCommit, name, base, tip, stream, reviewCommands }]; review: [{ status: 'active'|'published', name, reviewCommands: ['sd diff -s <name>', 'sd vdiff -s <name>'] } | { status: 'finished', mergeCommit, name, reviewCommands: ['sd diff -c <mergeCommit>', 'sd vdiff -c <mergeCommit>', 'sd sidequest inspect <mergeCommit>'] }]; finish: [{ status, name, commit, parents, cleanup: 'pruned'|'orphaned'|'finishing', reason: string|null, finishCheck: { bypassed }, receipt: { mergeCommit, parents, reviewCommands: ['sd diff -c <mergeCommit>', 'sd vdiff -c <mergeCommit>', 'sd sidequest inspect <mergeCommit>'] } }] or dry-run [{ status, name, stale, base, tip, finishCheck: { configured, mode, command, cwd }, review: { diffCommand: 'sd diff -s <name>', vdiffCommand: 'sd vdiff -s <name>' }, next }]; refresh: [{ status, name, stream }] or [{ status, name, stream, conflicts: [{ path }] }]; status: [{ name, state, stream, path, prBacked, remote?, remoteBranch?, localTip, remoteTip, drift, pr }]; close: [{ status: 'retired', name, stream, cleanup: 'pruned'|'orphaned', reason: string|null, receipt: { remote, sourceRef, targetRef, sourceTip, remoteTip, drift, pr } }]; abandon: [{ status, name }]; path: [{ name, path, state }]",
    },
    examples: [
      "sidequest start feature-x",
      "sidequest start feature-x -m run.host=claude -m run.sessionRef=abc",
      "sidequest start pr-review -e review",
      "sidequest start feature-x -z src/app.ts src/lib.ts",
      "sidequest metadata feature-x -p run.sessionRef=xyz -i run.sessionRef=abc",
      "sidequest metadata feature-x -x",
      "sidequest status pr-review",
      "sidequest close pr-review",
      "sidequest list",
      "sidequest diagnose feature-x",
      "sidequest recover feature-x -t <sha>",
      "sidequest finish feature-x -n",
      "sidequest finish feature-x",
      "sidequest finish feature-x -f",
      "sidequest finish -o alice",
      "sidequest finish -a",
      "sidequest refresh feature-x",
      "pull",
      "pull main",
      "push",
      "push review",
      "sync",
      "sidequest refresh",
      "sidequest history",
      "sidequest inspect <mergeCommit>",
      "sidequest review feature-x",
      "sidequest review <mergeCommit>",
      "sidequest abandon feature-x -f",
      "sidequest path feature-x",
      "sidequest reclaim",
      "sidequest reclaim <name>",
    ],
    description: "Manage sidequests: disposable local worktrees bound one-to-one to a stream. Remote work uses ordinary `sd pull`, `sd push`, and `sd sync`: argumentless `sd pull` uses only the existing bound branch; explicit `sd pull <target>` pulls exactly the recorded PR target from the bound remote; `sd push <branch>` explicitly establishes or changes the stream binding; and argumentless `sd push` publishes and transitions the sidequest to published using the stored binding. `sd sync` performs the bound pull then push on the stored branch and remote, and conflict continuation publishes on that binding. The pull safeguard rejects other branches or remotes before fetch; push branch and remote arguments follow push binding/publication rules instead. Finish is local integration of an unpublished sidequest, while close retires a published sidequest after review. Doctor remains the broader repo-scoped unregistered stray audit.",
    arguments: [
      { name: "op", summary: "Subcommand to run, such as start, list, finish, refresh, status, close, history, inspect, review, abandon, path, diagnose, or recover." },
      { name: "name", summary: "Sidequest name or a merge commit, depending on the subcommand." },
    ],
    labeledExamples: [
      { label: "List", command: "sidequest list", explanation: "List the active sidequests in JSON." },
      { label: "PR status", command: "sidequest status pr-review", explanation: "Inspect the local and remote review anchors for a PR-backed sidequest." },
      { label: "Close", command: "sidequest close pr-review", explanation: "Retire a published sidequest after review completion." },
    ],
    criticalCases: [
      "Remote work uses ordinary `sd pull`, `sd push`, and `sd sync`: argumentless pull uses only the existing bound branch, explicit `sd pull <target>` pulls the exact recorded PR target from the bound remote, and argumentless push publishes and transitions the sidequest to published after `sd push <branch>` establishes or changes the binding.",
      "For a bound sidequest, ordinary `sd sync` performs the bound pull then push on the stored branch and remote; if conflicts occur, resolve them and continue so publication resumes on that stored binding.",
      "Other branches or remotes are rejected before a bound sidequest pull fetches; this safeguard applies to pull, while push branch and remote arguments follow push binding/publication rules.",
      "Finish integrates an unpublished sidequest locally; after publication transitions it to published, close it after review completion or abandon it if the review was discarded.",
      "A finish from inside checks the broad origin-clean precondition before the configured finishCheck gate, so a dirty origin is refused immediately.",
    ],
    pitfalls: [
      "Run sidequest finish with -n before changing local-only sidequest state.",
      "Use ordinary 'sd pull', 'sd push', or 'sd sync' for remote work: argumentless pull stays on the existing bound branch, explicit pull names the recorded PR target, and argumentless push publishes from the stored binding.",
      "Use 'sd sync' for the bound pull-then-push workflow; after conflicts, continue so publication resumes on the stored branch and remote.",
      "Sidequest names are globally unique and shared across the local registry.",
    ],
    seeAlso: [{ label: "status", command: "sd help status" }, { label: "update", command: "sd help update" }],
    exitCodes: [{ code: 0, summary: "Command completed successfully." }, { code: 1, summary: "The command failed or the usage was invalid." }],
  },
  {
    path: ["sidequest", "reclaim"],
    summary: "Reclaim registered orphan sidequests from the repo/global sidequest scope.",
    effect: "local",
    input: {
      positionals: ["name"],
      flags: [],
    },
    output: {
      documented: true,
      schema: "{ ok: true; command: 'sidequest'; data: [{ name, path, status: 'removed'|'retained'|'skipped', reason? }] } | { ok: false; command: 'sidequest'; error: string; detail: { command: 'sidequest'; results: [{ name, path, status: 'removed'|'retained'|'skipped', reason? }] } }",
    },
    examples: ["sidequest reclaim", "sidequest reclaim <name>"],
    description: "Reclaim registered orphan sidequests from the local sidequest registry and global sidequest root. Without a name it walks the full list-like scope; with a name it targets that single entry. It only reclaims registered orphans, never broader repo-scoped unregistered stray worktrees, so doctor remains the broader repo-scoped unregistered stray audit. Each result item uses the removed/retained/skipped status tokens, and the overall command exits non-zero whenever any retained named or batch target remains.",
    arguments: [
      { name: "name", summary: "Optional sidequest name to reclaim; without it, reclaim walks the full list-like scope." },
    ],
    criticalCases: [
      "Only already-registered orphan sidequests are reclaimed; broader repo-scoped unregistered stray worktrees stay with doctor.",
    ],
    pitfalls: [
      "If any result items are retained, the command exits non-zero so the retained entries can be reviewed manually.",
    ],
    seeAlso: [{ label: "doctor", command: "sd help doctor" }, { label: "sidequest", command: "sd help sidequest" }],
    exitCodes: [
      { code: 0, summary: "All reclaim candidates were removed or skipped." },
      { code: 1, summary: "One or more reclaim candidates were retained and need manual review." },
    ],
  },
  { path: ["uninit"], summary: "Remove soda-managed git interlock state and the repo workspace. Restores prior core.hooksPath when the live generation still matches; otherwise retains the current path.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: true, schema: "{ repoRoot, workspaceDir, items: { kind, path, status, reason?, error? }[], removed, retained, skipped }" }, examples: ["uninit"] },
  { path: ["hooks"], summary: "Inspect soda-managed git hooks state. Adoption is automatic on the next sd command.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: true, schema: "{ action, repoRoot, ... }" }, examples: ["hooks status"] },
  { path: ["hooks", "status"], summary: "Report live managed-hooks state without auto-reconcile. Contention uses summary hooks-path-contention.", effect: "read", input: { positionals: [], flags: [] }, output: { documented: true, schema: "{ action, repoRoot, configuredHooksPath, isManaged, installed, healthy, summary, integrated, protected, contention }" }, examples: ["hooks status"] },
  { path: ["dev"], summary: "Developer-only commands.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: false }, examples: ["dev git-interlock status"] },
  { path: ["dev", "git-interlock"], summary: "Manage the local git interlock bypass marker.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: false }, examples: ["dev git-interlock status", "dev git-interlock enable"] },
  { path: ["dev", "git-interlock", "disable"], summary: "Disable raw git interlock hooks locally for this repo.", effect: "local", input: { positionals: [], flags: [{ name: "-d", type: "string", value: "<reason>", summary: "Reason for the bypass." }] }, output: { documented: false }, examples: ["dev git-interlock disable -d 'maintenance'"] },
  { path: ["dev", "git-interlock", "enable"], summary: "Enable raw git interlock hooks for this repo.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: false }, examples: ["dev git-interlock enable"] },
  { path: ["dev", "git-interlock", "status"], summary: "Report the local git interlock bypass state.", effect: "read", input: { positionals: [], flags: [] }, output: { documented: false }, examples: ["dev git-interlock status"] },
  { path: ["dev", "perf"], summary: "Manage the sd performance-breakdown toggle.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: false }, examples: ["dev perf status", "dev perf on"] },
  { path: ["dev", "perf", "on"], summary: "Enable perf breakdown capture for every sd command in this repo.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: false }, examples: ["dev perf on"] },
  { path: ["dev", "perf", "off"], summary: "Disable perf breakdown capture in this repo.", effect: "local", input: { positionals: [], flags: [] }, output: { documented: false }, examples: ["dev perf off"] },
  { path: ["dev", "perf", "status"], summary: "Report whether perf breakdown capture is enabled.", effect: "read", input: { positionals: [], flags: [] }, output: { documented: false }, examples: ["dev perf status"] },
];

export const commandSpecs: CommandSpec[] = rawCommandSpecs.map(completeCommandSpecMetadata);

const GIT_COVERAGE_BEGIN = "<!-- BEGIN GENERATED git-coverage -->";
const GIT_COVERAGE_END = "<!-- END GENERATED git-coverage -->";

const GIT_COVERAGE_SYMBOL = {
  full: "✅ full",
  partial: "🟡 partial",
  none: "🔁 raw git",
  native: "✨ soda-native",
};

/**
 * Render the git->sd equivalence manifest into the markdown region that
 * scripts/generate-git-coverage.mjs writes into docs/GIT-COVERAGE.md. The
 * returned string starts with the BEGIN marker and ends with the END marker so
 * callers can compare or splice the exact region without trailing whitespace.
 */
export function renderGitCoverage(specs: readonly CommandSpec[] = commandSpecs): string {
  const rows: Array<{ git: string; intent: string; sd: string; coverage: GitEquivalenceCoverage }> = [];
  for (const spec of specs) {
    for (const entry of spec.gitEquivalence ?? []) {
      rows.push({
        git: entry.git,
        intent: entry.intent,
        sd: entry.sd ?? `sd ${spec.path.join(" ")}`,
        coverage: entry.coverage,
      });
    }
  }
  rows.sort((a, b) => (a.git === b.git ? a.sd.localeCompare(b.sd) : a.git.localeCompare(b.git)));

  const lines = [
    GIT_COVERAGE_BEGIN,
    "<!-- Generated from the src/registry.ts gitEquivalence manifest by scripts/generate-git-coverage.mjs. Do not edit this region by hand. -->",
    "",
    "| Git command | Intent | sd surface | Coverage |",
    "| --- | --- | --- | --- |",
    ...rows.map((row) => `| \`${row.git}\` | ${row.intent} | \`${row.sd}\` | ${GIT_COVERAGE_SYMBOL[row.coverage]} |`),
    GIT_COVERAGE_END,
  ];
  return lines.join("\n");
}

function pathMatchesPrefix(path: string[], prefix: string[]): boolean {
  return prefix.every((part, index) => path[index] === part);
}

export function buildSchema(cliVersion: string, pathPrefix: string[] = [], summary = false) {
  const commands = commandSpecs.filter((command) => pathMatchesPrefix(command.path, pathPrefix));
  if (summary) {
    return {
      schemaVersion: SCHEMA_VERSION,
      cliVersion,
      commandCount: commands.length,
      commandPaths: commands.map((command) => command.path),
    };
  }

  return {
    schemaVersion: SCHEMA_VERSION,
    cliVersion,
    envelope: {
      stdout: "Every command emits a JSON envelope: success is { ok:true, command, schemaVersion, timingMs, data }; error is { ok:false, command, schemaVersion, timingMs, error, hint }. Invalid non-help usage returns a JSON error envelope and may include optional top-level `missingParameter`, `schema`, or `help` fields. timingMs is the command's execution time in milliseconds. `data` is one of three shapes per command: a list (T[]), a tree ({ <plural>: Node[] } with nested child arrays), or a single object. Some success envelopes also carry an optional top-level `meta` object when a command has cross-cutting information to report; it is absent when there is nothing to report. soda is JSON-only; only `sd help` and explicit `-h` screens are plain text. The global -V flag is the text exception and stays human-readable. `sd schema` itself is the self-describing catalog and is emitted unwrapped (with schemaVersion and timingMs).",
      stderr: "explicit help text and command-specific non-help diagnostics",
      successEnvelope: ["ok", "command", "schemaVersion", "timingMs", "data"],
      optionalSuccessEnvelope: ["meta"],
      errorEnvelope: ["ok", "command", "schemaVersion", "timingMs", "error", "hint", "schema"],
    },
    globalFlags: [
      {
        name: "-h",
        type: "boolean",
        summary: "Show command help (plain text).",
      },
      {
        name: "-V",
        type: "boolean",
        summary: "Show CLI version.",
      },
      {
        name: "-z",
        type: "boolean",
        summary: "Capture a performance breakdown for this command and write a JSON report to .sd/perf/.",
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
