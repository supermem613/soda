import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { StructuredResult, structured } from "../domain/StructuredResult.js";
import { runCommand, runGlobalCommand } from "../runtime.js";
import { SodaError, invalidPendingClName } from "../errors.js";
import { revParse, isAncestor, revListCount, hashObjectForPathNoWrite, lookupBlobAt, remoteRefTip } from "../git/plumbing.js";
import { writeWorktreeFiltered } from "../git/materialize.js";
import { pal } from "../git/pal.js";
import { readHeadDirect, worktreeName, mainGitDir } from "../git/head.js";
import { readStreams, currentStream, mutateStreams, recordTipHistory, reviewRef } from "../workspace/streams.js";
import { readGlobalSidequests, mutateGlobalSidequests } from "../workspace/globalSidequests.js";
import { migrateRepoSidequests } from "../sidequest/migrate.js";
import { runSidequestSetup, runSidequestCheck, planSidequestCheck, type SetupMode, type SetupOutcome } from "../sidequest/setup.js";
import {
  applyMetadataMutation,
  metadataFieldForWrite,
  metadataForEmit,
  metadataFromAssignments,
  parseMetadataAssignment,
  readSidequestMetadata,
  type SidequestMetadata,
} from "../sidequest/metadata.js";
import { ConfigResolver } from "../config/resolver.js";
import { assertSidequestsEnabledForRepo, sidequestsEnabledForRepo } from "../sidequest/policy.js";
import { readConflicts } from "../workspace/conflicts.js";
import { mergeTransactionExists } from "../workspace/mergeTransaction.js";
import { worktreeDir, repoWorkspaceDir, scratchIndexPath } from "../workspace/paths.js";
import { mutateState, normalizePath } from "../workspace/pending.js";
import { refreshStaleCheckout } from "../reconcile/staleCheckout.js";
import { resolveSidequestRoot, tryRemoveWorktreeDir, hollowWorktreeDir, sweepOrphanedSidequests, reclaimRegisteredOrphanedSidequests } from "../workspace/sidequestReclaim.js";
import type { PhysicalRemover } from "../workspace/sidequestReclaim.js";
import { repoIdentity, tryRepoIdentity, sameRepoIdentity, type RepoIdentity } from "../workspace/repoIdentity.js";
import { foldFootprint, recordMerge } from "./reconcileShared.js";
import { finalizeMerge } from "./submit.js";
import { mergeCommits } from "../merge/mergeCommits.js";
import { updateRefCas } from "../git/refs.js";
import { refreshUserIndexFromCommit } from "../git/indexRefresh.js";
import { DEFAULT_STREAM, isValidPendingClName } from "../domain/types.js";
import { readRecords } from "../journal/log.js";
import { journalDir } from "../journal/paths.js";
import type { SdGlobalOpts, SideRef, SidequestEntry } from "../domain/types.js";
import type { SdContext, GlobalCtx } from "../context.js";
import { productionHost } from "../platform/host.js";
import { formatRawError } from "../formatters/index.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull } from "../domain/runtime-type.js";

const WINDOWS_MAX_PATH = 260;
const WINDOWS_SHORT_SIDEQUEST_ROOT = "s";
const DISABLED_STATE_ADVANCING_VERBS = new Set(["start", "finish", "refresh", "recover"]);

/**
 * sd sidequest [<op>] [<name>] — a native, disposable worktree bound 1:1 to a
 * stream. A sidequest is an isolated unit of work an agent STARTS, then FINISHES
 * (folds back into the origin LOCAL repo, no remote) or ABANDONS (discards).
 *
 *   sd sidequest start <name>    fork a stream off the current state and check it
 *                                out as a linked git worktree (no caller switch).
 *   sd sidequest                 print the subcommand help (the bare form).
 *   sd sidequest list            list active sidequests as JSON.
 *   sd sidequest finish [<name>] merge the sidequest stream back into its origin
 *                                stream/branch as a 2-parent commit, then prune.
 *                                With no name, finish the lone sidequest of the
 *                                current worktree.
 *   sd sidequest abandon <name>  remove a sidequest without finishing (-f forces).
 *   sd sidequest path <name>     print the sidequest's worktree absolute path.
 *   sd sidequest reclaim [<name>] remove registered orphaned sidequest worktrees.
 *
 * Sidequests live in ONE global registry (`~/.sd/sidequests.json`) keyed by a
 * globally-unique name, each carrying a `repoRoot` backlink. `start`/`finish` are
 * repo-bound (they fork/fold the current line, so they build a full repo context);
 * `list`/`path`/`abandon`/`diagnose`/`recover`/`reclaim` run from ANYWHERE,
 * resolving each entry's repo from its backlink, so they never require the cwd to
 * be inside a repo.
 */
export function registerSidequest(globals: SdGlobalOpts) {
  return async (
    op: string | undefined,
    name: string | undefined,
    cmdOpts: {
      root?: string;
      f?: boolean;
      force?: boolean;
      to?: string;
      dryRun?: boolean;
      setup?: string;
      owner?: string;
      all?: boolean;
      sparse?: string[];
      fromStream?: string;
      description?: string;
      abandoned?: boolean;
      metadata?: string[];
      set?: string | string[];
      unset?: string | string[];
      ifMatch?: string | string[];
      clear?: boolean;
    },
  ) => {
    const verb = op ?? "";
    const owner = cmdOpts.owner ?? parseOwnerFromArgv(process.argv);
    const all = Boolean(cmdOpts.all) || parseAllFromArgv(process.argv);
    const sparsePathsOpt = verb === "start" ? (cmdOpts.sparse ?? parseSparsePathsFromArgv(process.argv)) : undefined;
    const metadataPairsOpt = verb === "start"
      ? [...(cmdOpts.metadata ?? []), ...parseMetadataPairsFromArgv(process.argv)]
      : undefined;
    if (verb === "") {
      const io = globals.host ?? productionHost;
      io.out(
        formatRawError(
          "sidequest",
          "soda: missing required argument 'op'.",
          "Run 'sd help sidequest' for usage.",
          {
            missingParameter: "op",
            schema: "sd schema sidequest",
          },
        ),
      );
      io.exit(1);
    }
    if (verb === "start" || verb === "finish" || verb === "refresh" || verb === "status" || verb === "close") {
      return runCommand("sidequest", globals, async (ctx) => {
        const disabled = !sidequestsEnabledForRepo(ctx);
        if (disabled && DISABLED_STATE_ADVANCING_VERBS.has(verb)) {
          assertSidequestsEnabled(ctx);
        }
        await migrateRepoSidequests(ctx.repoRoot, ctx.workspaceDir, ctx.homeDir);
        if (verb === "start") {
          requireName(verb, name);
          return startSidequest(ctx, name!, cmdOpts.root, cmdOpts.setup, owner, sparsePathsOpt, cmdOpts.fromStream, metadataPairsOpt);
        }
        if (verb === "finish") {
          return finishSidequest(ctx, name, Boolean(cmdOpts.dryRun), Boolean(cmdOpts.force), owner, all, cmdOpts.description);
        }
        if (verb === "refresh") {
          return refreshSidequest(ctx, name);
        }
        if (verb === "status") {
          return runWithDisabledState(disabled, () => statusSidequest(ctx, name));
        }
        return runWithDisabledState(disabled, () => closeSidequest(ctx, name));
      }, {}, verb === "status" ? "shared" : "exclusive");
    }
    if (verb === "history") {
      return runCommand("sidequest", globals, async (ctx) =>
        runWithDisabledState(
          !sidequestsEnabledForRepo(ctx),
          () => historySidequests(ctx),
        ));
    }
    if (verb === "inspect") {
      return runCommand("sidequest", globals, async (ctx) =>
        runWithDisabledState(
          !sidequestsEnabledForRepo(ctx),
          () => inspectSidequest(ctx, name),
        ));
    }
    if (verb === "review") {
      return runCommand("sidequest", globals, async (ctx) =>
        runWithDisabledState(
          !sidequestsEnabledForRepo(ctx),
          () => reviewSidequest(ctx, name),
        ));
    }
    return runGlobalCommand("sidequest", globals, async (gctx) => {
      const preMigrationTargetRepoRoot = gctx.repoRoot
        ?? (name ? readGlobalSidequests(gctx.homeDir).sidequests[name]?.repoRoot : undefined);
      if (
        verb === "recover"
        && preMigrationTargetRepoRoot
        && !sidequestsEnabledForRepo({ repoRoot: preMigrationTargetRepoRoot, homeDir: gctx.homeDir })
      ) {
        assertSidequestsEnabledForRepo({ repoRoot: preMigrationTargetRepoRoot, homeDir: gctx.homeDir });
      }
      if (gctx.repoRoot) {
        await migrateRepoSidequests(gctx.repoRoot, repoWorkspaceDir(gctx.repoRoot), gctx.homeDir);
      }
      const targetRepoRoot = preMigrationTargetRepoRoot
        ?? (name ? readGlobalSidequests(gctx.homeDir).sidequests[name]?.repoRoot : undefined);
      // Missing origin .git must not call repoWorkspaceDir/mainGitDir. Those
      // stat origin/.git and turn a husk abandon into soda: internal error.
      const disabled = targetRepoRoot && fs.existsSync(path.join(targetRepoRoot, ".git"))
        ? !sidequestsEnabledForRepo({ repoRoot: targetRepoRoot, homeDir: gctx.homeDir })
        : false;
      switch (verb) {
        case "list":
          return runWithDisabledState(disabled, () => listSidequests(gctx, owner));
        case "metadata":
          requireName(verb, name);
          return runWithDisabledState(disabled, () => updateSidequestMetadataCommand(gctx, name!, cmdOpts));
        case "abandon":
          return runWithDisabledState(
            disabled,
            () => abandonSidequest(name, Boolean(cmdOpts.force ?? cmdOpts.f), gctx.homeDir, owner, gctx.mainRepoRoot),
          );
        case "path": {
          requireName(verb, name);
          return runWithDisabledState(disabled, () => pathSidequest(name!, gctx.homeDir));
        }
        case "diagnose":
          return runWithDisabledState(disabled, () => diagnoseSidequests(gctx, name));
        case "recover":
          requireName(verb, name);
          return recoverSidequest(name!, cmdOpts.to, gctx.homeDir);
        case "reclaim":
          return runWithDisabledState(disabled, () => reclaimSidequests(name, gctx));
        default:
          throw new SodaError({
            sdMessage: verb === "sync" ? "soda: unknown sidequest sync subcommand." : `soda: unknown 'sd sidequest' subcommand '${verb}'.`,
            hint: "Use: sd sidequest start <name> | sd sidequest list | sd sidequest metadata <name> | sd sidequest diagnose [<name>] | sd sidequest finish [<name>] | sd sidequest refresh [<name>] | sd sidequest status [<name>] | sd sidequest close [<name>] | sd sidequest history | sd sidequest inspect <mergeCommit|name> | sd sidequest review <name|mergeCommit> | sd sidequest abandon <name> | sd sidequest path <name> | sd sidequest reclaim [<name>]. Use ordinary 'sd sync' inside bound sidequests for remote updates.",
          });
      }
    }, (gctx) => globalSidequestMutationRepoRoots(verb, name, owner, gctx),
    verb === "abandon" || verb === "recover" || verb === "reclaim" ? "exclusive" : "shared");
  };
}

function globalSidequestMutationRepoRoots(
  verb: string,
  name: string | undefined,
  owner: string | undefined,
  gctx: GlobalCtx,
): string[] {
  if (verb !== "abandon" && verb !== "recover" && verb !== "reclaim") {
    return [];
  }
  const entries = Object.values(readGlobalSidequests(gctx.homeDir).sidequests);
  if (name) {
    const entry = entries.find((candidate) => candidate.name === name);
    return entry ? [entry.repoRoot] : [];
  }
  const hereIdentity = gctx.mainRepoRoot ? tryRepoIdentity(gctx.mainRepoRoot) : null;
  return entries
    .filter((entry) => !owner || entry.owner === owner)
    .filter((entry) => !gctx.mainRepoRoot || (hereIdentity !== null && belongsToRepo(entry, hereIdentity)))
    .map((entry) => entry.repoRoot);
}

function assertSidequestsEnabled(ctx: SdContext): void {
  assertSidequestsEnabledForRepo(ctx);
}

function addDisabledState(result: ResultSet | StructuredResult): ResultSet | StructuredResult {
  if (result instanceof ResultSet) {
    if (result.isEmpty()) {
      result.addRecord([{ tag: "enabled", value: false }]);
      return result;
    }
    for (const record of result.records) {
      record.fields.unshift({ tag: "enabled", value: false });
    }
    return result;
  }
  if (Array.isArray(result.data)) {
    const data = result.data.length === 0
      ? [{ enabled: false }]
      : result.data.map((item) =>
        isObjectOrNull(item) && item !== null && !Array.isArray(item)
          ? { enabled: false, ...item }
          : { enabled: false, value: item });
    return structured(result.command, data);
  }
  if (isObjectOrNull(result.data) && result.data !== null) {
    return structured(result.command, { enabled: false, ...result.data });
  }
  return structured(result.command, { enabled: false, value: result.data });
}

async function runWithDisabledState(
  disabled: boolean,
  operation: () => ResultSet | StructuredResult | Promise<ResultSet | StructuredResult>,
): Promise<ResultSet | StructuredResult> {
  try {
    const result = await operation();
    return disabled ? addDisabledState(result) : result;
  } catch (error) {
    if (!disabled || !(error instanceof SodaError)) {
      throw error;
    }
    const existingDetail = isObjectOrNull(error.detail) && error.detail !== null && !Array.isArray(error.detail)
      ? error.detail
      : error.detail === undefined
        ? {}
        : { commandDetail: error.detail };
    type SodaErrorValueContract = {
      sdMessage: string;
      hint?: string;
      exitCode: number;
      code?: string;
      detail: JsonObject;
      cause: unknown;
    };
const sodaError: SodaErrorValueContract = {
      sdMessage: error.sdMessage,
      exitCode: error.exitCode,
      detail: { ...existingDetail, enabled: false },
      cause: error,
    };
    if (error.hint !== undefined) {
      sodaError.hint = error.hint;
    }
    if (error.code !== undefined) {
      sodaError.code = error.code;
    }
    throw new SodaError(sodaError);
  }
}

function requireName(verb: string, name: string | undefined): void {
  if (!name) {
    throw new SodaError({ sdMessage: `soda: 'sd sidequest ${verb}' needs a sidequest name.` });
  }
}

function parseOwnerFromArgv(argv: string[]): string | undefined {
  const literal = argv.findIndex((arg) => arg === "-o");
  if (literal >= 0 && literal + 1 < argv.length) {
    return argv[literal + 1];
  }
  return undefined;
}

function parseSparsePathsFromArgv(argv: string[]): string[] | undefined {
  const sparseIndex = argv.findIndex((arg) => arg === "-z");
  if (sparseIndex < 0) {
    return undefined;
  }
  const paths: string[] = [];
  for (let i = sparseIndex + 1; i < argv.length; i++) {
    const current = argv[i];
    if (current.startsWith("--")) {
      break;
    }
    paths.push(current);
  }
  return paths.length > 0 ? paths : undefined;
}

/** Collect repeatable `-m key=value` tokens. */
function parseMetadataPairsFromArgv(argv: string[]): string[] {
  const pairs: string[] = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "-m") {
      const next = argv[i + 1];
      if (next !== undefined && !next.startsWith("-")) {
        pairs.push(next);
        i += 1;
      }
      continue;
    }
  }
  return pairs;
}

function validateSparsePaths(repoRoot: string, sparsePaths: string[] | undefined): void {
  if (!sparsePaths || sparsePaths.length === 0) {
    return;
  }
  for (const sparsePath of sparsePaths) {
    const resolvedPath = path.resolve(repoRoot, sparsePath);
    const relativePath = path.relative(repoRoot, resolvedPath);
    if (relativePath.startsWith("..") || path.isAbsolute(relativePath)) {
      throw new SodaError({
        sdMessage: `soda: sparse path must be inside the repository: ${sparsePath}`,
        hint: "Use a path relative to the repository root.",
      });
    }
    if (!fs.existsSync(resolvedPath)) {
      throw new SodaError({
        sdMessage: `soda: sparse path does not exist in the repository: ${sparsePath}`,
        hint: "Choose an existing path relative to the repository root.",
      });
    }
  }
}

function parseConfiguredSparsePaths(raw: string): string[] {
  const parts = raw.split(",");
  const paths = parts.map((part) => part.trim());
  if (paths.some((part) => part.length === 0)) {
    throw new SodaError({
      sdMessage: "soda: sidequest.sparse contains an empty path segment.",
      hint: "Use a comma-separated list of repository-relative paths, for example: src,docs",
    });
  }
  return paths;
}

function resolveSparsePaths(ctx: SdContext, sparseOpt: string[] | undefined): string[] | undefined {
  if (sparseOpt !== undefined) {
    return sparseOpt;
  }
  const configured = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir })
    .resolve("sidequest.sparse")?.value;
  return configured === undefined ? undefined : parseConfiguredSparsePaths(configured);
}

function resolveRootWithinWindowsPathBudget(repoRoot: string, root: string, name: string, baseSha: string, explicitRoot: boolean): string {
  if (process.platform !== "win32") {
    return root;
  }
  const longestPath = longestTrackedPath(repoRoot, baseSha);
  if (longestPath.length === 0 || fitsWindowsPathBudget(root, name, longestPath)) {
    return root;
  }
  const fallback = path.join(path.parse(repoRoot).root, WINDOWS_SHORT_SIDEQUEST_ROOT);
  if (!explicitRoot && fitsWindowsPathBudget(fallback, name, longestPath)) {
    return fallback;
  }
  const attempted = path.join(root, name, longestPath).length;
  const fallbackLength = path.join(fallback, name, longestPath).length;
  throw new SodaError({
    sdMessage: `soda: sidequest path would exceed Windows MAX_PATH (${attempted}/${WINDOWS_MAX_PATH}): ${path.join(root, name)}`,
    hint: explicitRoot
      ? `Use a shorter -r. The shortest automatic fallback would be ${fallback} (${fallbackLength}/${WINDOWS_MAX_PATH}).`
      : `Use a shorter sidequest name or configure sidequest.root. The automatic fallback ${fallback} would still be ${fallbackLength}/${WINDOWS_MAX_PATH}.`,
  });
}

function fitsWindowsPathBudget(root: string, name: string, longestPath: string): boolean {
  return path.join(root, name, longestPath).length < WINDOWS_MAX_PATH;
}

function longestTrackedPath(repoRoot: string, ref: string): string {
  const tree = pal.commit.lsTreeRecursiveZ(ref, repoRoot);
  if (tree.status !== 0) {
    throw new SodaError({ sdMessage: `soda: failed to inspect tracked paths for sidequest path budget: ${tree.stderr.trim()}` });
  }
  let longest = "";
  for (const record of tree.stdout.split("\0")) {
    if (!record) {
      continue;
    }
    const tab = record.indexOf("\t");
    if (tab < 0) {
      continue;
    }
    const trackedPath = record.slice(tab + 1);
    if (trackedPath.length > longest.length) {
      longest = trackedPath;
    }
  }
  return longest;
}

/** Self-parse the boolean `-a` from argv, mirroring parseOwnerFromArgv, so batch
 * finish works regardless of which commander registration parsed the flags. */
function parseAllFromArgv(argv: string[]): boolean {
  return argv.some((arg) => arg === "-a");
}

/**
 * True when `entry` belongs to the repo whose identity is `hereIdentity`. An
 * entry carries its origin repo's identity, captured at start. Identity is never
 * derived from the raw repoRoot path (that is the fragile compare this class
 * fixed), so an entry without a stored identity simply does not match; repair a
 * stale registry with `sd doctor fix`.
 */
function belongsToRepo(entry: SidequestEntry, hereIdentity: RepoIdentity): boolean {
  return entry.repoIdentity !== undefined && sameRepoIdentity(/* SAFETY: asserted as RepoIdentity. */ entry.repoIdentity as RepoIdentity, hereIdentity);
}

/** The main repo root (parent of the common `.git`) — the stable repo identity. */
function mainRepoRootOf(repoRoot: string): string {
  return path.dirname(mainGitDir(repoRoot));
}

async function startSidequest(
  ctx: SdContext,
  name: string,
  rootOpt: string | undefined,
  setupOpt?: string,
  owner?: string,
  sparseOpt?: string[],
  fromStreamOpt?: string,
  metadataPairs?: string[],
): Promise<ResultSet> {
  // Reclaim any orphaned husk this repo left behind before minting new work.
  // Best-effort and registry-scoped: a still-pinned husk must never fail start.
  await sweepOrphanedSidequests(ctx.repoRoot, ctx.homeDir);

  if (!isValidPendingClName(name)) {
    throw invalidPendingClName(name);
  }
  if (name === DEFAULT_STREAM) {
    throw new SodaError({ sdMessage: "soda: 'default' is reserved; choose another sidequest name." });
  }
  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === undefined) {
    streams = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === undefined) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  if (!fromStreamOpt && streams.streams[name]) {
    throw new SodaError({
      sdMessage: `soda: a stream named ${name} already exists.`,
      hint: "Choose a different sidequest name.",
    });
  }
  // Names are GLOBALLY unique: a sidequest is addressable from any repo by name.
  if (readGlobalSidequests(ctx.homeDir).sidequests[name]) {
    throw new SodaError({
      sdMessage: `soda: a sidequest named ${name} already exists.`,
      hint: "Sidequest names are global; 'sd sidequest' lists them. Choose another name.",
    });
  }

  const head = readHeadDirect(ctx.repoRoot);
  if (!head.sha) {
    throw new SodaError({ sdMessage: "soda: cannot start a sidequest on an unborn HEAD." });
  }
  let baseSha = head.sha;
  const currentOriginStream = currentStream(streams, ctx.wtName);
  let sidequestStream = name;
  let originStream = currentOriginStream;
  let originRef =
    currentOriginStream === DEFAULT_STREAM
      ? head.ref ?? `refs/sd/streams/${currentOriginStream}`
      : `refs/sd/streams/${currentOriginStream}`;
  let sidequestState: SidequestEntry["state"] = "active";
  let sidequestRef = `refs/sd/streams/${name}`;
  if (fromStreamOpt) {
    const inherited = streams.streams[fromStreamOpt];
    if (!inherited) {
      throw new SodaError({
        sdMessage: `soda: no such stream ${fromStreamOpt}.`,
        hint: "Run 'sd stream' to list streams.",
      });
    }
    if (!inherited.remoteBranch || !inherited.pr?.sourceRef) {
      throw new SodaError({
        sdMessage: `soda: stream ${fromStreamOpt} is not PR-backed.`,
        hint: "Publish or adopt the review stream first, then start the sidequest from it.",
      });
    }
    const inheritedTip = revParse(`refs/sd/streams/${fromStreamOpt}`, ctx.repoRoot);
    if (!inheritedTip) {
      throw new SodaError({ sdMessage: `soda: stream ${fromStreamOpt} has no commits.` });
    }
    baseSha = inheritedTip;
    sidequestStream = fromStreamOpt;
    originStream = fromStreamOpt;
    originRef = `refs/sd/streams/${fromStreamOpt}`;
    sidequestState = "published";
    sidequestRef = `refs/sd/streams/${fromStreamOpt}`;
  }

  const sparsePaths = resolveSparsePaths(ctx, sparseOpt);
  validateSparsePaths(ctx.repoRoot, sparsePaths);
  const root = resolveRootWithinWindowsPathBudget(
    ctx.repoRoot,
    resolveSidequestRoot(ctx.repoRoot, ctx.workspaceDir, rootOpt, ctx.homeDir, ctx.globals.workingDir ?? ctx.repoRoot),
    name,
    baseSha,
    rootOpt !== undefined,
  );
  const sqPath = path.join(root, name);
  if (fs.existsSync(sqPath)) {
    throw new SodaError({
      sdMessage: `soda: sidequest path already exists: ${sqPath}.`,
      hint: "Remove it or choose another name / -r.",
    });
  }
  fs.mkdirSync(root, { recursive: true });

  // Ordinary sidequests fork a child stream at the fork point; `-e`
  // reuses the inherited bound stream instead.
  if (!fromStreamOpt) {
    const mk = pal.refs.updateRef(sidequestRef, baseSha, ctx.repoRoot);
    if (mk.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to create sidequest stream ref: ${mk.stderr.trim()}` });
    }
  }

  const sparse = Boolean(sparsePaths && sparsePaths.length > 0);
  const add = sparse
    ? pal.worktree.addNoCheckout(sqPath, sidequestRef, ctx.repoRoot)
    : pal.worktree.addDetach(sqPath, sidequestRef, ctx.repoRoot);
  if (add.status !== 0) {
    if (!fromStreamOpt) {
      pal.refs.deleteRef(sidequestRef, ctx.repoRoot, baseSha);
    }
    throw new SodaError({ sdMessage: `soda: failed to add sidequest worktree: ${add.stderr.trim()}` });
  }
  if (sparse) {
    const init = pal.worktree.sparseCheckoutInitCone(sqPath);
    if (init.status !== 0) {
      pal.worktree.removeForce(sqPath, ctx.repoRoot);
      if (!fromStreamOpt) {
        pal.refs.deleteRef(sidequestRef, ctx.repoRoot, baseSha);
      }
      throw new SodaError({ sdMessage: `soda: failed to initialize sparse checkout in sidequest worktree: ${init.stderr.trim()}` });
    }
    const set = pal.worktree.sparseCheckoutSet(sparsePaths!, sqPath);
    if (set.status !== 0) {
      pal.worktree.removeForce(sqPath, ctx.repoRoot);
      if (!fromStreamOpt) {
        pal.refs.deleteRef(sidequestRef, ctx.repoRoot, baseSha);
      }
      throw new SodaError({ sdMessage: `soda: failed to set sparse checkout paths for sidequest worktree: ${set.stderr.trim()}` });
    }
  }
  const wtName = worktreeName(sqPath);
  const createdAt = new Date().toISOString();
  let startMetadata: SidequestEntry["metadata"];
  if (metadataPairs && metadataPairs.length > 0) {
    let validated;
    try {
      validated = metadataFromAssignments(metadataPairs);
    } catch (err) {
      throw new SodaError({
        sdMessage: `soda: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
        hint: "Pass -m key=value (repeatable).",
      });
    }
    if (!validated.ok) {
      throw new SodaError({
        sdMessage: `soda: ${validated.reason}.`,
        hint: "Shrink or drop metadata pairs and retry start.",
      });
    }
    startMetadata = metadataFieldForWrite(validated.metadata);
  }

  await mutateStreams(ctx.workspaceDir, (s) => {
    if (!fromStreamOpt && !s.streams[name]) {
      s.streams[name] = { name, createdAt, tip: baseSha };
      recordTipHistory(s.streams[name], "sidequest-start", baseSha, null);
    }
    // Pin the sidequest worktree onto its stream so sd run inside it is on the inherited line.
    s.current[wtName] = sidequestStream;
  });
  const entry: SidequestEntry = {
    name,
    path: sqPath,
    wtName,
    originWtName: ctx.wtName,
    repoRoot: mainRepoRootOf(ctx.repoRoot),
    repoIdentity: repoIdentity(mainRepoRootOf(ctx.repoRoot)),
    stream: sidequestStream,
    originStream,
    originRef,
    baseSha,
    state: sidequestState,
    createdAt,
  };
  if (owner !== undefined) {
    entry.owner = owner;
  }
  if (startMetadata !== undefined) {
    entry.metadata = startMetadata;
  }
  // Re-check global uniqueness UNDER THE LOCK, not just at the early read above:
  // two concurrent starts can both pass the unlocked check, so the authoritative
  // decision happens here while the registry is held. The loser rolls back every
  // artifact it created so a lost race never leaves orphaned worktree/stream state.
  let lostRace = false;
  await mutateGlobalSidequests(ctx.homeDir, (s) => {
    if (s.sidequests[name]) {
      lostRace = true;
      return;
    }
    s.sidequests[name] = entry;
  });
  if (lostRace) {
    pal.worktree.removeForce(sqPath, ctx.repoRoot);
    if (!fromStreamOpt) {
      pal.refs.deleteRef(sidequestRef, ctx.repoRoot);
    }
    await mutateStreams(ctx.workspaceDir, (s) => {
      delete s.current[wtName];
      if (!fromStreamOpt) {
        delete s.streams[name];
      }
    });
    throw new SodaError({
      sdMessage: `soda: a sidequest named ${name} already exists.`,
      hint: "Sidequest names are global; 'sd sidequest' lists them. Choose another name.",
    });
  }

  // Best-effort dependency bootstrap so the fresh worktree is usable (node_modules
  // is gitignored, so a new worktree has none). Runs AFTER the sidequest is safely
  // registered: a failed or skipped setup must never roll back the sidequest.
  const setupMode = resolveSetupMode(ctx, setupOpt);
  const setup = runSidequestSetup(sqPath, setupMode, { sparse, sparsePaths: sparsePaths ?? [] });
  await mutateGlobalSidequests(ctx.homeDir, (s) => {
    const e = s.sidequests[name];
    if (e) {
      e.setup = setup.status;
    }
  });

  const rs = new ResultSet("sidequest");
  rs.addRecord(
    [
      { tag: "name", value: name },
      { tag: "path", value: sqPath },
      { tag: "stream", value: sidequestStream },
      { tag: "originStream", value: originStream },
      { tag: "owner", value: owner ?? null },
      { tag: "base", value: baseSha },
      { tag: "status", value: "started" },
      ...setupRecordFields(setup),
    ],
    `Started sidequest ${name} at ${sqPath}.${setupMessageSuffix(setup)}`,
  );
  return rs;
}

/**
 * Resolve the dependency-bootstrap mode: an explicit `--setup <mode>` wins,
 * otherwise the `sidequest.setup` config value (default `auto`). Unknown values
 * fall back to `auto` so a typo never silently disables bootstrap.
 */
function resolveSetupMode(ctx: SdContext, setupOpt: string | undefined): SetupMode {
  const raw =
    setupOpt ??
    new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir })
      .resolve("sidequest.setup")?.value;
  if (raw === "off" || raw === "install") {
    return raw;
  }
  return "auto";
}

/** The bootstrap outcome fields appended to the started record. */
function setupRecordFields(setup: SetupOutcome): Array<{ tag: string; value: string }> {
  const fields: Array<{ tag: string; value: string }> = [{ tag: "bootstrapStatus", value: setup.status }];
  if (setup.manager) {
    fields.push({ tag: "bootstrapManager", value: setup.manager });
  }
  if (setup.command) {
    fields.push({ tag: "bootstrapCommand", value: setup.command });
  }
  fields.push({ tag: "bootstrapReason", value: setup.reason });
  if (setup.hint) {
    fields.push({ tag: "bootstrapHint", value: setup.hint });
  }
  if (setup.nodeWarning) {
    fields.push({ tag: "bootstrapNodeWarning", value: setup.nodeWarning });
  }
  return fields;
}

/** Human-readable tail appended to the start message describing the bootstrap. */
function setupMessageSuffix(setup: SetupOutcome): string {
  if (setup.status === "installed") {
    return ` Installed dependencies with \`${setup.command}\`.`;
  }
  if (setup.status === "failed") {
    return ` Dependency setup failed: ${setup.reason}. Run the install manually in the worktree.`;
  }
  if (setup.hint) {
    return ` Skipped dependency setup: ${setup.reason} Run \`${setup.hint}\` manually.`;
  }
  return ` Skipped dependency setup: ${setup.reason}.`;
}

/** Commits the origin gained since a sidequest's fork point (drift indicator). */
function originAhead(entry: SidequestEntry): number {
  try {
    const originTip = revParse(entry.originRef, entry.repoRoot);
    if (!originTip) {
      return 0;
    }
    return revListCount(entry.baseSha, originTip, entry.repoRoot);
  } catch {
    return 0;
  }
}

function safeStreamTip(entry: SidequestEntry): string | null {
  try {
    return revParse(`refs/sd/streams/${entry.stream}`, entry.repoRoot);
  } catch {
    return null;
  }
}

function deriveLastActivity(entry: SidequestEntry): string | null {
  const tip = safeStreamTip(entry);
  if (!tip) {
    return null;
  }
  const out = pal.commit.logFormat(["-1", "--format=%ct", tip], entry.repoRoot);
  if (out.status !== 0) {
    return null;
  }
  const parsed = Number(out.stdout.trim());
  if (!Number.isFinite(parsed)) {
    return null;
  }
  return new Date(parsed * 1000).toISOString();
}

function discoverFinishedSidequestRecords(repoRoot: string): Array<{
  mergeCommit: string;
  name: string;
  base: string;
  tip: string;
  stream: string;
  originStream: string | null;
  originRef: string | null;
  reviewCommands: string[];
}> {
  const out = pal.commit.logFormat(["--all", "--format=%H%x09%B"], repoRoot);
  if (out.status !== 0) {
    throw new SodaError({ sdMessage: `soda: could not inspect sidequest history in ${repoRoot}: ${out.stderr.trim()}` });
  }

  const records: Array<{
    mergeCommit: string;
    name: string;
    base: string;
    tip: string;
    stream: string;
    originStream: string | null;
    originRef: string | null;
    reviewCommands: string[];
  }> = [];
  const blocks = splitCommitLogBlocks(out.stdout);
  for (const block of blocks) {
    const sep = block.indexOf("\t");
    if (sep < 0) {
      continue;
    }
    const mergeCommit = block.slice(0, sep).trim();
    const message = block.slice(sep + 1);
    const trailers = new Map<string, string>();
    for (const line of message.split(/\n/)) {
      const trailer = line.match(/^([A-Za-z0-9.-]+):\s*(.*)$/);
      if (trailer && trailer[1].startsWith("Sidequest-")) {
        trailers.set(trailer[1], trailer[2].trim());
      }
    }

    const name = trailers.get("Sidequest-Name");
    const base = trailers.get("Sidequest-Base");
    const tip = trailers.get("Sidequest-Tip");
    const stream = trailers.get("Sidequest-Stream");
    if (!name || !base || !tip || !stream || !mergeCommit) {
      continue;
    }

    records.push({
      mergeCommit,
      name,
      base,
      tip,
      stream,
      originStream: trailers.get("Sidequest-Origin-Stream") ?? null,
      originRef: trailers.get("Sidequest-Origin-Ref") ?? null,
      reviewCommands: reviewCommandsForCommit(mergeCommit),
    });
  }
  return records;
}

function splitCommitLogBlocks(stdout: string): string[] {
  const blocks: string[] = [];
  let current: string[] = [];
  for (const line of stdout.replace(/\r\n/g, "\n").replace(/\r/g, "\n").split("\n")) {
    if (/^[0-9a-f]{40}\t/.test(line)) {
      if (current.length > 0) {
        blocks.push(current.join("\n"));
      }
      current = [line];
      continue;
    }
    if (current.length > 0) {
      current.push(line);
    }
  }
  if (current.length > 0) {
    blocks.push(current.join("\n"));
  }
  return blocks;
}

function historySidequests(ctx: SdContext): StructuredResult {
  return structured("sidequest", discoverFinishedSidequestRecords(ctx.repoRoot));
}

function inspectSidequest(ctx: SdContext, target: string | undefined): StructuredResult {
  if (!target) {
    throw new SodaError({ sdMessage: "soda: 'sd sidequest inspect' needs a merge commit or sidequest name." });
  }
  const normalized = target.trim();
  const hit = resolveFinishedSidequestRecord(ctx.repoRoot, normalized);
  if (!hit) {
    throw new SodaError({
      sdMessage: `soda: no finished sidequest found for ${normalized}.`,
      hint: "Run 'sd sidequest history' to list finished sidequests.",
    });
  }
  return structured("sidequest", [hit]);
}

function reviewSidequest(ctx: SdContext, target: string | undefined): StructuredResult {
  if (!target) {
    throw new SodaError({ sdMessage: "soda: 'sd sidequest review' needs a sidequest name or merge commit." });
  }
  const normalized = target.trim();
  const here = mainRepoRootOf(ctx.repoRoot);
  const hereIdentity = repoIdentity(here);
  const entry = Object.values(readGlobalSidequests(ctx.homeDir).sidequests).find(
    (candidate) => belongsToRepo(candidate, hereIdentity) && candidate.name === normalized && (candidate.state === "active" || candidate.state === "published"),
  );
  if (entry) {
    return structured("sidequest", [{ status: entry.state, name: entry.name, reviewCommands: reviewCommandsForStream(entry.stream) }]);
  }
  const hit = resolveFinishedSidequestRecord(ctx.repoRoot, normalized);
  if (!hit) {
    throw new SodaError({
      sdMessage: `soda: no sidequest found for ${normalized}.`,
      hint: "Run 'sd sidequest history' to list finished sidequests or 'sd sidequest' to list active ones.",
    });
  }
  return structured("sidequest", [{ status: "finished", mergeCommit: hit.mergeCommit, name: hit.name, reviewCommands: hit.reviewCommands }]);
}

function resolveFinishedSidequestRecord(repoRoot: string, target: string): {
  mergeCommit: string;
  name: string;
  base: string;
  tip: string;
  stream: string;
  originStream: string | null;
  originRef: string | null;
  reviewCommands: string[];
} | null {
  const normalized = target.trim();
  const records = discoverFinishedSidequestRecords(repoRoot);
  const resolvedCommit = pal.history.resolveCommit(normalized, repoRoot);
  return (
    records.find((record) => {
      if (resolvedCommit && record.mergeCommit === resolvedCommit) {
        return true;
      }
      return record.name === normalized;
    }) ?? null
  );
}

function listSidequests(gctx: GlobalCtx, owner: string | undefined): ResultSet {
  const registry = readGlobalSidequests(gctx.homeDir);
  // Inside a repo, scope to that repo (the behavior in-repo callers expect);
  // outside any repo, list every sidequest across every repo.
  const all = Object.values(registry.sidequests);
  const hereIdentity = gctx.mainRepoRoot ? tryRepoIdentity(gctx.mainRepoRoot) : null;
  const scoped = gctx.mainRepoRoot
    ? (hereIdentity ? all.filter((e) => belongsToRepo(e, hereIdentity)) : [])
    : all;
  const filtered = owner ? scoped.filter((e) => e.owner === owner) : scoped;
  const rs = new ResultSet("sidequest");
  for (const e of filtered.sort((a, b) => a.name.localeCompare(b.name))) {
    const scope = hereIdentity && belongsToRepo(e, hereIdentity) ? "repo-local" : "global";
    rs.addRecord(
      [
        { tag: "name", value: e.name },
        { tag: "path", value: e.path },
        { tag: "stream", value: e.stream },
        { tag: "originStream", value: e.originStream },
        { tag: "owner", value: e.owner ?? null },
        { tag: "state", value: e.state },
        { tag: "mergedCommit", value: e.mergedCommit ?? null },
        { tag: "tip", value: safeStreamTip(e) },
        { tag: "lastActivity", value: deriveLastActivity(e) },
        { tag: "originAhead", value: originAhead(e) },
        { tag: "repoRoot", value: e.repoRoot },
        { tag: "scope", value: scope },
        { tag: "metadata", value: metadataForEmit(readSidequestMetadata(e)) },
      ],
      `${e.name} -> ${e.path}`,
    );
  }
  return rs;
}

function asStringList(value: string | string[] | undefined): string[] {
  if (value === undefined) {
    return [];
  }
  return Array.isArray(value) ? value : [value];
}

async function updateSidequestMetadataCommand(
  gctx: GlobalCtx,
  name: string,
  cmdOpts: {
    set?: string | string[];
    unset?: string | string[];
    ifMatch?: string | string[];
    clear?: boolean;
  },
): Promise<ResultSet> {
  // Matrix v5 public surface via commander: -p set, -u unset, -i if-match, -x clear.
  const setRaw = asStringList(cmdOpts.set);
  const unsetKeys = asStringList(cmdOpts.unset);
  const ifMatchRaw = asStringList(cmdOpts.ifMatch);
  const clear = Boolean(cmdOpts.clear);
  if (!clear && setRaw.length === 0 && unsetKeys.length === 0) {
    throw new SodaError({
      sdMessage: "soda: 'sd sidequest metadata' needs -p, -u, and/or -x.",
      hint: "Example: sd sidequest metadata <name> -p run.host=claude -i run.host=old",
    });
  }

  let setPairs: SidequestMetadata | undefined;
  let ifMatch: SidequestMetadata | undefined;
  try {
    if (setRaw.length > 0) {
      const parsed = metadataFromAssignments(setRaw);
      if (!parsed.ok) {
        throw new SodaError({ sdMessage: `soda: ${parsed.reason}.` });
      }
      setPairs = parsed.metadata ?? {};
    }
    if (ifMatchRaw.length > 0) {
      ifMatch = {};
      for (const raw of ifMatchRaw) {
        const pair = parseMetadataAssignment(raw);
        ifMatch[pair.key] = pair.value;
      }
    }
  } catch (err) {
    if (err instanceof SodaError) {
      throw err;
    }
    throw new SodaError({
      sdMessage: `soda: ${(/* SAFETY: asserted as Error. */ err as Error).message}`,
      hint: "Pass -p key=value / -i key=value.",
    });
  }

  let nextMetadata: SidequestMetadata | undefined;
  let casFailed = false;
  let failReason: string | undefined;
  await mutateGlobalSidequests(gctx.homeDir, (registry) => {
    const entry = registry.sidequests[name];
    if (!entry) {
      failReason = `no such sidequest ${name}`;
      return;
    }
    if (gctx.mainRepoRoot) {
      const hereIdentity = tryRepoIdentity(gctx.mainRepoRoot);
      if (!hereIdentity || !belongsToRepo(entry, hereIdentity)) {
        failReason = `sidequest ${name} is outside the current scope`;
        return;
      }
    }
    const result = applyMetadataMutation(readSidequestMetadata(entry), {
      set: setPairs,
      unset: unsetKeys,
      clear,
      ifMatch,
    });
    if (!result.ok) {
      casFailed = Boolean(result.casFailed);
      failReason = result.reason;
      return;
    }
    nextMetadata = result.metadata;
    const written = metadataFieldForWrite(result.metadata);
    if (written === undefined) {
      delete entry.metadata;
    } else {
      entry.metadata = written;
    }
  });
  if (failReason) {
    type SodaErrorValueContract2 = { sdMessage: string; hint: string; code?: string };
const sodaError: SodaErrorValueContract2 = {
      sdMessage: `soda: ${failReason}.`,
      hint: casFailed
        ? "Re-read metadata with 'sd sidequest list' and retry with matching -i values."
        : "Run 'sd sidequest list' to inspect sidequests.",
    };
    if (casFailed) {
      sodaError.code = "metadata-cas-failed";
    }
    throw new SodaError(sodaError);
  }

  const rs = new ResultSet("sidequest");
  rs.addRecord(
    [
      { tag: "name", value: name },
      { tag: "status", value: "updated" },
      { tag: "metadata", value: metadataForEmit(nextMetadata) },
    ],
    `Updated metadata for sidequest ${name}.`,
  );
  return rs;
}

export async function reclaimSidequests(name: string | undefined, gctx: GlobalCtx, remover: PhysicalRemover = tryRemoveWorktreeDir): Promise<ResultSet> {
  const registry = readGlobalSidequests(gctx.homeDir);
  const all = Object.values(registry.sidequests);
  const hereIdentity = gctx.mainRepoRoot ? tryRepoIdentity(gctx.mainRepoRoot) : null;
  const scoped = gctx.mainRepoRoot
    ? (hereIdentity ? all.filter((e) => belongsToRepo(e, hereIdentity)) : [])
    : all;
  const scopeNames = new Set(scoped.map((entry) => entry.name));

  let targets: SidequestEntry[];
  if (name) {
    const match = registry.sidequests[name];
    if (!match) {
      throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
    }
    if (!scopeNames.has(name)) {
      throw new SodaError({ sdMessage: `soda: sidequest ${name} is outside the current scope.`, hint: "Run 'sd sidequest' to list sidequests." });
    }
    if (match.state !== "orphaned") {
      throw new SodaError({ sdMessage: `soda: sidequest ${name} is not an orphaned sidequest (state=${match.state}).`, hint: "Reclaim only orphaned sidequests." });
    }
    targets = [match];
  } else {
    targets = scoped.filter((entry) => entry.state === "orphaned").sort((a, b) => a.name.localeCompare(b.name));
  }

  const outcomes = await reclaimRegisteredOrphanedSidequests(
    targets.map((entry) => ({ name: entry.name, path: entry.path, repoRoot: entry.repoRoot })),
    gctx.homeDir,
    remover,
    { currentCwd: gctx.cwd },
  );
  const sortedOutcomes = [...outcomes].sort((a, b) => a.name.localeCompare(b.name));

  const retained = sortedOutcomes.filter((outcome) => outcome.status === "retained");
  if (retained.length > 0) {
    const firstRetained = retained[0];
    throw new SodaError({
      sdMessage: `soda: could not reclaim sidequest ${firstRetained.name}.`,
      hint: "Run 'sd sidequest reclaim <name>' to retry this orphan, or 'sd doctor fix' for broader repo-scoped stray worktree audits.",
      exitCode: 1,
      detail: {
        command: "sidequest",
        results: sortedOutcomes.map((outcome) => ({ name: outcome.name, path: outcome.path, status: outcome.status })),
      },
    });
  }

  const rs = new ResultSet("sidequest");
  for (const outcome of sortedOutcomes) {
    rs.addRecord(
      [
        { tag: "status", value: outcome.status },
        { tag: "name", value: outcome.name },
        { tag: "path", value: outcome.path },
      ],
      `${outcome.status === "removed" ? "Removed" : outcome.status === "retained" ? "Retained" : "Skipped"} sidequest ${outcome.name}.`,
    );
  }
  return rs;
}

function diagnoseSidequests(gctx: GlobalCtx, name: string | undefined): StructuredResult {
  const registry = readGlobalSidequests(gctx.homeDir);
  const all = Object.values(registry.sidequests);
  const hereIdentity = gctx.mainRepoRoot ? tryRepoIdentity(gctx.mainRepoRoot) : null;
  const scoped = name
    ? all.filter((e) => e.name === name)
    : gctx.mainRepoRoot
      ? (hereIdentity ? all.filter((e) => belongsToRepo(e, hereIdentity)) : [])
      : all;
  if (name && scoped.length === 0) {
    throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
  }
  return structured("sidequest", scoped.map((entry) => diagnoseOne(entry)));
}

function diagnoseOne(entry: SidequestEntry) {
  const tip = safeStreamTip(entry);
  const originTip = revParse(entry.originRef, entry.repoRoot);
  const mergeBase = tip && originTip ? pal.history.mergeBase(tip, originTip, entry.repoRoot).stdout.trim() || null : null;
  const staleBase = Boolean(mergeBase && mergeBase !== entry.baseSha);
  const worktreeExists = fs.existsSync(entry.path);
  const lastPull = lastJournalCommand(entry, "pull");
  return {
    name: entry.name,
    stream: entry.stream,
    state: entry.state,
    path: entry.path,
    worktreeExists,
    repoRoot: entry.repoRoot,
    originStream: entry.originStream,
    originRef: entry.originRef,
    baseSha: entry.baseSha,
    streamTip: tip,
    originTip,
    mergeBase,
    staleBase,
    originAhead: originAhead(entry),
    lastPullEventId: lastPull?.eventId ?? null,
    lastPullAt: lastPull?.ts ?? null,
    tipHistory: readTipHistory(entry),
    recommendation: staleBase ? `Run 'sd sidequest recover ${entry.name} -t <known-good-tip>' before finishing.` : "No semantic sidequest corruption detected.",
  };
}

function readTipHistory(entry: SidequestEntry): unknown[] {
  try {
    return readStreams(repoWorkspaceDir(entry.repoRoot)).streams[entry.stream]?.tipHistory ?? [];
  } catch {
    return [];
  }
}

async function recoverSidequest(name: string, to: string | undefined, homeDir: string): Promise<StructuredResult> {
  if (!to) {
    throw new SodaError({ sdMessage: "soda: sidequest recover requires -t <tip>." });
  }
  const entry = readGlobalSidequests(homeDir).sidequests[name];
  if (!entry) {
    throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
  }
  const tip = pal.history.resolveCommit(to, entry.repoRoot);
  if (!tip) {
    throw new SodaError({ sdMessage: `soda: recovery tip ${to} is not a commit in ${entry.repoRoot}.` });
  }
  await assertSidequestClean(entry, "recover");
  const originTip = revParse(entry.originRef, entry.repoRoot);
  const mergeBase = originTip ? pal.history.mergeBase(tip, originTip, entry.repoRoot).stdout.trim() || entry.baseSha : entry.baseSha;
  const update = pal.refs.updateRef(`refs/sd/streams/${entry.stream}`, tip, entry.repoRoot);
  if (update.status !== 0) {
    throw new SodaError({ sdMessage: `soda: failed to recover sidequest stream ${entry.stream}: ${update.stderr.trim()}` });
  }
  if (fs.existsSync(entry.path)) {
    pal.worktree.removeForce(entry.path, entry.repoRoot);
  }
  const add = pal.worktree.addDetach(entry.path, `refs/sd/streams/${entry.stream}`, entry.repoRoot);
  if (add.status !== 0) {
    throw new SodaError({ sdMessage: `soda: recovered ref but failed to refresh worktree: ${add.stderr.trim()}` });
  }
  await mutateGlobalSidequests(homeDir, (registry) => {
    if (registry.sidequests[name]) {
      registry.sidequests[name].baseSha = mergeBase;
      registry.sidequests[name].state = "active";
      delete registry.sidequests[name].mergedCommit;
    }
  });
  await mutateStreams(repoWorkspaceDir(entry.repoRoot), (streams) => {
    const stream = streams.streams[entry.stream];
    if (stream) {
      recordTipHistory(stream, "sidequest-recover", tip);
      stream.tip = tip;
    }
  });
  return structured("sidequest", [{
    status: "recovered",
    name,
    stream: entry.stream,
    tip,
    baseSha: mergeBase,
    path: entry.path,
  }]);
}

function lastJournalCommand(entry: SidequestEntry, command: string): { eventId: string; ts: string } | null {
  try {
    const records = readRecords(journalDir(repoWorkspaceDir(entry.repoRoot)));
    const hit = records.find(
      (record) =>
        record.type === "begin" &&
        record.command === command &&
        (record.recovery?.stream === entry.stream || record.recovery?.sidequest === entry.name || record.worktree === entry.wtName),
    );
    return hit && hit.type === "begin" ? { eventId: hit.eventId, ts: hit.ts } : null;
  } catch {
    return null;
  }
}

function pathSidequest(name: string, homeDir: string): ResultSet {
  const entry = readGlobalSidequests(homeDir).sidequests[name];
  if (!entry) {
    throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
  }
  const rs = new ResultSet("sidequest");
  rs.addRecord(
    [
      { tag: "name", value: entry.name },
      { tag: "path", value: entry.path },
      { tag: "state", value: entry.state },
    ],
    entry.path,
  );
  return rs;
}

function resolveRefreshTarget(ctx: SdContext, name: string | undefined): SidequestEntry {
  const registry = readGlobalSidequests(ctx.homeDir);
  const here = mainRepoRootOf(ctx.repoRoot);
  const hereIdentity = repoIdentity(here);
  if (name) {
    const entry = registry.sidequests[name];
    if (!entry || !belongsToRepo(entry, hereIdentity)) {
      throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
    }
    return entry;
  }
  const mine = Object.values(registry.sidequests).filter((e) => belongsToRepo(e, hereIdentity) && e.wtName === ctx.wtName);
  if (mine.length === 1) {
    return mine[0];
  }
  if (mine.length === 0) {
    throw new SodaError({
      sdMessage: "soda: no sidequest of this worktree to refresh.",
      hint: "Start one with 'sd sidequest start <name>', or name the sidequest to refresh.",
    });
  }
  throw new SodaError({
    sdMessage: `soda: ${mine.length} sidequests of this worktree; name the one to refresh.`,
    hint: `Run 'sd sidequest refresh <name>'. 'sd sidequest' lists them.`,
  });
}

async function refreshSidequest(ctx: SdContext, name: string | undefined): Promise<StructuredResult> {
  const entry = resolveRefreshTarget(ctx, name);
  await assertSidequestClean(entry, "refresh");
  const originTip = revParse(entry.originRef, entry.repoRoot);
  if (!originTip) {
    throw new SodaError({ sdMessage: `soda: could not resolve origin ref ${entry.originRef} for sidequest ${entry.name}.` });
  }
  const streamRef = `refs/sd/streams/${entry.stream}`;
  const currentTip = revParse(streamRef, entry.repoRoot);
  if (!currentTip) {
    throw new SodaError({ sdMessage: `soda: sidequest stream ${entry.stream} has no commits.` });
  }
  if (originTip === entry.baseSha) {
    return structured("sidequest", [{ status: "up-to-date", name: entry.name, stream: entry.stream }]);
  }

  if (currentTip === entry.baseSha) {
    const updateRef = pal.refs.updateRef(streamRef, originTip, entry.repoRoot);
    if (updateRef.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to move sidequest stream ${entry.stream} to ${originTip}: ${updateRef.stderr.trim()}` });
    }
    const checkout = pal.worktree.checkoutDetach(originTip, entry.path);
    if (checkout.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to move sidequest worktree ${entry.name} to ${originTip}: ${checkout.stderr.trim()}` });
    }
    await mutateGlobalSidequests(ctx.homeDir, (s) => {
      const e = s.sidequests[entry.name];
      if (e) {
        e.baseSha = originTip;
      }
    });
    return structured("sidequest", [{ status: "refreshed", name: entry.name, stream: entry.stream }]);
  }

  const sqCtx = sidequestContext(ctx, entry);
  const currentRef: SideRef = {
    ref: entry.stream,
    name: `sidequest ${entry.name}`,
    kind: "stream",
    location: "local",
    current: true,
    commit: currentTip,
  };
  const otherRef: SideRef = {
    ref: entry.originRef.replace(/^refs\/heads\//, ""),
    name: entry.originStream === DEFAULT_STREAM ? entry.originRef.replace(/^refs\/heads\//, "") : `stream ${entry.originStream}`,
    kind: entry.originStream === DEFAULT_STREAM ? "branch" : "stream",
    location: "local",
    current: false,
    commit: originTip,
  };
  const { conflicts } = await recordMerge(sqCtx, {
    ours: currentTip,
    theirs: originTip,
    origin: "sidequest-refresh",
    currentRef,
    otherRef,
    targetRef: streamRef,
    sidequest: { name: entry.name, stream: entry.stream },
    label: "refresh",
    force: false,
  });
  if (conflicts.length > 0) {
    return structured("sidequest", [
      {
        status: "conflicted",
        name: entry.name,
        stream: entry.stream,
        conflicts: conflicts.map((c) => ({ path: c.path })),
      },
    ]);
  }
  await finalizeMerge(sqCtx, { d: `Refresh sidequest ${entry.name} from ${otherRef.name}` });
  await markRefreshed(entry.name, originTip, ctx.homeDir);
  return structured("sidequest", [{ status: "refreshed", name: entry.name, stream: entry.stream }]);
}

type PublishedSidequestDrift = "up-to-date" | "local-ahead" | "remote-ahead" | "diverged" | "review-missing" | "unknown";

interface PublishedSidequestReviewState {
  remote: string;
  remoteBranch: string | null;
  sourceRef: string;
  targetRef: string;
  localTip: string | null;
  remoteTip: string | null;
  drift: PublishedSidequestDrift;
  pr: JsonObject | null;
}

function statusSidequest(ctx: SdContext, name: string | undefined): StructuredResult {
  const entry = resolveRefreshTarget(ctx, name);
  return structured("sidequest", [inspectSidequestStatus(entry)]);
}

function inspectSidequestStatus(entry: SidequestEntry) {
  const localTip = safeStreamTip(entry);
  if (entry.state !== "published") {
    return {
      name: entry.name,
      state: entry.state,
      stream: entry.stream,
      path: entry.path,
      prBacked: false,
      localTip,
      remoteTip: null,
      drift: "local-only",
      pr: null,
    };
  }
  const review = resolvePublishedSidequestReview(entry);
  return {
    name: entry.name,
    state: entry.state,
    stream: entry.stream,
    path: entry.path,
    prBacked: true,
    remote: review.remote,
    remoteBranch: review.remoteBranch,
    localTip: review.localTip,
    remoteTip: review.remoteTip,
    drift: review.drift,
    pr: review.pr,
  };
}

function resolvePublishedSidequestReview(entry: SidequestEntry): PublishedSidequestReviewState {
  const workspaceDir = repoWorkspaceDir(entry.repoRoot);
  const streams = readStreams(workspaceDir);
  const stream = streams.streams[entry.stream];
  if (!stream) {
    throw new SodaError({
      sdMessage: `soda: could not find stream ${entry.stream} for sidequest ${entry.name}.`,
      hint: "Run 'sd sidequest diagnose' to inspect sidequest state.",
    });
  }
  const remote = stream.remote ?? "origin";
  const sourceRef = stream.pr?.sourceRef ?? reviewRef(stream.remoteBranch);
  const targetRef = stream.pr?.targetRef ?? reviewRef(streams.defaultBranch ?? "main");
  if (!sourceRef || !targetRef) {
    throw new SodaError({
      sdMessage: `soda: stream ${entry.stream} is missing PR anchors needed to inspect or close sidequest ${entry.name}.`,
      hint: "Run 'sd status' to inspect the binding, then establish or repair binding metadata with 'sd push <branch> -t <target>' before retrying.",
    });
  }
  const localTip = safeStreamTip(entry);
  const remoteTip = remoteRefTip(remote, sourceRef, entry.repoRoot);
  return {
    remote,
    remoteBranch: stream.remoteBranch ?? null,
    sourceRef,
    targetRef,
    localTip,
    remoteTip,
    drift: classifyPublishedSidequestDrift(localTip, remoteTip, entry.repoRoot),
    pr: stream.pr ? { ...stream.pr } : null,
  };
}

function classifyPublishedSidequestDrift(localTip: string | null, remoteTip: string | null, repoRoot: string): PublishedSidequestDrift {
  if (!localTip) {
    return "unknown";
  }
  if (!remoteTip) {
    return "review-missing";
  }
  if (remoteTip === localTip) {
    return "up-to-date";
  }
  if (isAncestor(remoteTip, localTip, repoRoot)) {
    return "local-ahead";
  }
  if (isAncestor(localTip, remoteTip, repoRoot)) {
    return "remote-ahead";
  }
  return "diverged";
}

async function closeSidequest(ctx: SdContext, name: string | undefined): Promise<StructuredResult> {
  const entry = resolveRefreshTarget(ctx, name);
  if (entry.state !== "published") {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} is not PR-backed/published.`,
      hint: "Only sidequests started from a published review stream can be closed.",
    });
  }
  await assertSidequestClean(entry, "close");
  const review = resolvePublishedSidequestReview(entry);
  if (!review.localTip) {
    throw new SodaError({ sdMessage: `soda: sidequest stream ${entry.stream} has no commits to close.` });
  }
  return closePublishedSidequest(ctx, entry, review);
}

async function closePublishedSidequest(
  ctx: SdContext,
  entry: SidequestEntry,
  review: PublishedSidequestReviewState,
): Promise<StructuredResult> {
  const leaseTip = review.localTip;
  if (!leaseTip) {
    throw new SodaError({ sdMessage: `soda: sidequest stream ${entry.stream} has no commits to close.` });
  }
  type PruneOptsValueContract = { leaseTip: string; mergedCommit: null; worktree?: "hollow" };
const pruneOpts: PruneOptsValueContract = {
    leaseTip,
    mergedCommit: null,
  };
  if (ctx.wtName === entry.wtName) {
    pruneOpts.worktree = "hollow";
  }
  const pruneOutcome = await pruneSidequest(
    entry,
    pruneOpts,
    ctx.homeDir,
  );
  if (pruneOutcome === "leaseFailed") {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} advanced during close.`,
      hint: `Run 'sd sidequest status ${entry.name}' and retry the close once the review state is stable.`,
    });
  }
  const { cleanup, reason } = finishCleanup(pruneOutcome);
  return structured("sidequest", [{
    status: "retired",
    name: entry.name,
    stream: entry.stream,
    cleanup,
    reason,
    receipt: {
      remote: review.remote,
      sourceRef: review.sourceRef,
      targetRef: review.targetRef,
      sourceTip: review.localTip,
      remoteTip: review.remoteTip,
      drift: review.drift,
      pr: review.pr,
    },
  }]);
}

/** Resolve the sidequest a nameless `finish` targets: the lone one for this worktree. */
function resolveFinishTarget(ctx: SdContext, name: string | undefined): SidequestEntry {
  const registry = readGlobalSidequests(ctx.homeDir);
  const here = mainRepoRootOf(ctx.repoRoot);
  const hereIdentity = repoIdentity(here);
  if (name) {
    const entry = registry.sidequests[name];
    if (!entry || !belongsToRepo(entry, hereIdentity)) {
      throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
    }
    return entry;
  }
  const mine = Object.values(registry.sidequests).filter(
    (e) => belongsToRepo(e, hereIdentity) && e.originWtName === ctx.wtName,
  );
  if (mine.length === 1) {
    return mine[0];
  }
  if (mine.length === 0) {
    throw new SodaError({
      sdMessage: "soda: no sidequest of this worktree to finish.",
      hint: "Start one with 'sd sidequest start <name>', or name the sidequest to finish.",
    });
  }
  throw new SodaError({
    sdMessage: `soda: ${mine.length} sidequests of this worktree; name the one to finish.`,
    hint: `Run 'sd sidequest finish <name>'. 'sd sidequest' lists them.`,
  });
}

async function finishSidequest(
  ctx: SdContext,
  name: string | undefined,
  dryRun: boolean,
  force: boolean,
  owner?: string,
  all?: boolean,
  description?: string,
): Promise<StructuredResult> {
  // Batch fan-in: `-o <id>` or `-a` finish every matching sidequest in
  // this repo. A name always names a single target and wins over batch flags.
  if (description && !name && (owner || all)) {
    throw new SodaError({
      sdMessage: "soda: description cannot be applied to a batch finish. One authored description cannot describe several independent folds.",
      hint: "Finish each sidequest by name with its own description.",
    });
  }
  if (!name && (owner || all)) {
    return finishBatch(ctx, dryRun, force, owner);
  }
  const entry = resolveFinishTarget(ctx, name);
  return finishEntry(ctx, entry, dryRun, force, description);
}

/**
 * Finish every sidequest in this repo that matches the batch selector, reusing
 * the single-finish engine per entry. Because finishing one entry folds it into
 * origin and advances the origin ref, a later co-based entry becomes stale; the
 * batch refreshes such an entry onto the advanced origin before folding it. A
 * clean refresh proceeds to the fold; a conflicting refresh yields a per-item
 * `needs-refresh` receipt and the batch moves on. Entries are ordered by name so
 * the receipt array is deterministic. No interactive prompts; no cross-repo batch.
 */
async function finishBatch(ctx: SdContext, dryRun: boolean, force: boolean, owner: string | undefined): Promise<StructuredResult> {
  const hereIdentity = repoIdentity(mainRepoRootOf(ctx.repoRoot));
  const scoped = Object.values(readGlobalSidequests(ctx.homeDir).sidequests).filter((e) => belongsToRepo(e, hereIdentity));
  const selected = owner ? scoped.filter((e) => e.owner === owner) : scoped;
  if (selected.length === 0) {
    throw new SodaError({
      sdMessage: owner ? `soda: no sidequests found for owner ${owner}.` : "soda: no sidequests to finish in this repo.",
      hint: "Run 'sd sidequest' to list sidequests.",
    });
  }
  const ordered = [...selected].sort((a, b) => a.name.localeCompare(b.name));
  const records: unknown[] = [];
  for (const sel of ordered) {
    // Re-read: an earlier fold in this batch may have advanced origin and moved
    // this entry's recorded baseSha, so always work from the current registry.
    let entry = readGlobalSidequests(ctx.homeDir).sidequests[sel.name];
    if (!entry) {
      continue;
    }
    if (!dryRun && entry.state === "active") {
      const originTip = revParse(entry.originRef, entry.repoRoot);
      if (originTip && originTip !== entry.baseSha) {
        const refreshed = await refreshSidequest(ctx, entry.name);
        const refreshRec = (/* SAFETY: asserted as Array<JsonObject>. */ refreshed.data as Array<JsonObject>)[0];
        if (refreshRec && refreshRec.status === "conflicted") {
          records.push({ ...refreshRec, status: "needs-refresh" });
          continue;
        }
        entry = readGlobalSidequests(ctx.homeDir).sidequests[sel.name] ?? entry;
      }
    }
    const result = await finishEntry(ctx, entry, dryRun, force);
    for (const rec of /* SAFETY: asserted as unknown[]. */ result.data as unknown[]) {
      records.push(rec);
    }
  }
  return structured("sidequest", records);
}

async function finishEntry(ctx: SdContext, entry: SidequestEntry, dryRun: boolean, force: boolean, description?: string): Promise<StructuredResult> {

  // An orphaned sidequest is terminal: its work was already folded (or
  // discarded) and only the directory husk remains, awaiting reclaim. Re-running
  // finish here must never re-merge; refuse with a clear pointer to reclaim.
  if (entry.state === "orphaned") {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} is orphaned; its work was already finished${entry.mergedCommit ? ` as ${entry.mergedCommit}` : ""}.`,
      hint: "Its directory could not be removed earlier. Run 'sd doctor fix', or start a new sidequest to reclaim it.",
    });
  }

  // Finish folds the sidequest INTO its origin line and prunes the sidequest.
  // It may run either from the origin worktree (folds into the checked-out
  // worktree) or from inside the sidequest itself (a cwd-independent ref-level
  // fold that advances the origin ref by CAS, leaving the origin worktree to
  // refresh lazily on its next command). Any other worktree would fold into the
  // wrong line of work.
  const fromInside = ctx.wtName === entry.wtName;
  const fromOrigin = ctx.wtName === entry.originWtName;
  if (!fromInside && !fromOrigin) {
    throw new SodaError({
      sdMessage: `soda: 'sd sidequest finish ${entry.name}' must run from the origin worktree or from inside the sidequest.`,
      hint: "Finish it from its origin worktree, or from inside the sidequest itself.",
    });
  }

  if (entry.state === "published") {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} is PR-backed/published and cannot be finished locally.`,
      hint: `Use 'sd sidequest close ${entry.name}' after review completion, or 'sd sidequest abandon ${entry.name}' if the review is discarded.`,
    });
  }

  // Sidequest-side safety: never finish over unfinished work in the sidequest,
  // or its uncommitted state would be silently lost when the sidequest is pruned.
  await assertSidequestClean(entry, "finish");

  const theirs = revParse(`refs/sd/streams/${entry.stream}`, entry.repoRoot);
  if (!theirs) {
    throw new SodaError({ sdMessage: `soda: sidequest stream ${entry.stream} has no commits.` });
  }
  // The fold parent and target ref come from the recorded origin, not the current
  // HEAD, so finish is correct from the origin worktree AND from inside the
  // sidequest (where HEAD is the stream tip, not the origin tip). Finish refuses
  // a stale sidequest below, so at a successful fold originTip === baseSha.
  const originTip = revParse(entry.originRef, entry.repoRoot);
  const ours = originTip;
  if (!ours) {
    throw new SodaError({ sdMessage: "soda: the origin worktree has no commits to finish into." });
  }
  const stale = Boolean(originTip && originTip !== entry.baseSha);
  if (dryRun) {
    const streamTip = safeStreamTip(entry);
    const tipCommit = streamTip ?? entry.baseSha;
    const dryRunCheckConfig = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir })
      .resolve("sidequest.finishCheck")?.value;
    const finishCheck = planSidequestCheck(entry.path, dryRunCheckConfig);
    return structured("sidequest", [{
      status: "planned",
      name: entry.name,
      stream: entry.stream,
      stale,
      current: originTip,
      incoming: streamTip,
      base: entry.baseSha,
      tip: tipCommit,
      finishCheck,
      review: {
        diffCommand: `sd diff -s ${entry.name}`,
        vdiffCommand: `sd vdiff -s ${entry.name}`,
      },
      next: stale ? [`sd sidequest refresh ${entry.name}`] : [`sd sidequest finish ${entry.name}`],
    }]);
  }
  if (stale) {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} must be refreshed before finish can touch the origin.`,
      hint: `Run 'sd sidequest refresh ${entry.name}', resolve conflicts inside the sidequest, then run 'sd sidequest finish ${entry.name}'.`,
    });
  }
  const expectedBase = originTip ? pal.history.mergeBase(theirs, originTip, entry.repoRoot).stdout.trim() || null : null;
  if (expectedBase && expectedBase !== entry.baseSha) {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} metadata is stale; baseSha ${entry.baseSha} no longer matches merge-base ${expectedBase}.`,
      hint: `Run 'sd sidequest diagnose ${entry.name}', then 'sd sidequest recover ${entry.name} -t <known-good-tip>' before finishing.`,
    });
  }

  // Gate the fold on a configured check. Run it in the refreshed sidequest
  // worktree where deps are present, BEFORE the merge exists, so a failing tree
  // never lands in origin. off/unset is today's ungated behavior; auto skips
  // loudly when there is no real test script.
  const finishCheckConfig = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir })
    .resolve("sidequest.finishCheck")?.value;
  // -f bypasses the gate for the rare case an operator must fold despite a
  // red or unrunnable check. It is only a real bypass when a check is actually
  // configured; on off/unset there is nothing to skip, so no bypass is recorded.
  const bypassCheck = force && planSidequestCheck(entry.path, finishCheckConfig).configured;
  // Front-run the from-inside unscoped guard with identical arguments: this
  // pre-check is provably no stricter, and it leaves the origin-worktree path
  // untouched because its narrower scoping is intentional.
  if (fromInside) {
    assertOriginClean(entry.repoRoot, entry.name);
  }
  if (!force) {
    const finishCheck = runSidequestCheck(entry.path, finishCheckConfig);
    if (finishCheck.status === "failed") {
      throw new SodaError({
        sdMessage: `soda: finish check for sidequest ${entry.name} failed (${finishCheck.reason}).`,
        hint: `Fix the failing check in the sidequest worktree, then run 'sd sidequest finish ${entry.name}' again. The sidequest remains active.`,
        detail: {
          sidequest: {
            name: entry.name,
            state: "active",
            path: entry.path,
            stream: entry.stream,
          },
          finishCheck: (() => {
            const check: JsonObject = {
              status: finishCheck.status,
              cwd: entry.path,
            };
            if (finishCheck.command !== undefined) {
              check.command = finishCheck.command;
            }
            if (finishCheck.exitCode !== undefined) {
              check.exitCode = finishCheck.exitCode;
            }
            if (finishCheck.timedOut !== undefined) {
              check.timedOut = finishCheck.timedOut;
            }
            if (finishCheck.durationMs !== undefined) {
              check.durationMs = finishCheck.durationMs;
            }
            if (finishCheck.stdout) {
              check.stdout = finishCheck.stdout;
            }
            if (finishCheck.stderr) {
              check.stderr = finishCheck.stderr;
            }
            return check;
          })(),
          next: [
            "fix the failing check in the sidequest worktree",
            `sd sidequest finish ${entry.name}`,
          ],
        },
      });
    }
  }
  // The check can take a while; in multi-agent operation origin may advance
  // during the run. Re-check staleness immediately before merging so a
  // concurrent origin update is never silently overwritten.
  const originTipAfterCheck = revParse(entry.originRef, entry.repoRoot);
  if (originTipAfterCheck && originTipAfterCheck !== entry.baseSha) {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} must be refreshed before finish can touch the origin.`,
      hint: `Run 'sd sidequest refresh ${entry.name}', resolve conflicts inside the sidequest, then run 'sd sidequest finish ${entry.name}'.`,
    });
  }

  // From inside the sidequest, fold at the ref level: no origin worktree is
  // checked out in this process, so build the merged tree at object level and
  // advance the origin ref by CAS, then sync the origin worktree to the fold in
  // this same process (see finishFromInside).
  if (fromInside) {
    if (theirs === ours || isAncestor(theirs, ours, entry.repoRoot)) {
      const outcome = await pruneSidequest(entry, { leaseTip: theirs, mergedCommit: ours, worktree: "hollow" }, ctx.homeDir);
      const { cleanup, reason } = finishCleanup(outcome);
      if (outcome === "leaseFailed") {
        await markFinishing(entry.name, ctx.homeDir);
      }
      return finishResult(entry.name, ours, null, cleanup, reason, bypassCheck);
    }
    // From inside the sidequest the finish sync writes the whole merged tree
    // into the origin worktree, so keep this guard broad and refuse any real
    // dirt rather than advancing the ref then failing the sync.
    assertOriginClean(entry.repoRoot, entry.name);
    return await finishFromInside(ctx, entry, { ours, theirs, bypassCheck, description });
  }

  // From the origin worktree the fold writes into the checked-out tree, so only
  // refuse when a dirty path would actually collide with the fold's write
  // footprint; this keeps unrelated origin dirt from blocking the finish.
  const base = pal.history.mergeBase(ours, theirs, ctx.repoRoot);
  const baseSha = base.status === 0 ? base.stdout.trim() || null : null;
  const footprint = baseSha ? foldFootprint(ctx.repoRoot, baseSha, ours, theirs) : new Set<string>();
  assertOriginClean(ctx.repoRoot, entry.name, footprint);

  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === undefined) {
    streams = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === undefined) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  const originStream = currentStream(streams, ctx.wtName);
  const head = readHeadDirect(ctx.repoRoot);

  // The sidequest folds back into the line it was STARTED on (its recorded
  // origin), not whatever line the origin worktree happens to be on now. If the
  // worktree was switched to a different stream (or branch) since start, refuse:
  // folding into the current line would merge into the wrong line of work, and
  // the merge writes into this worktree which is no longer on the origin line.
  const originMoved =
    originStream !== entry.originStream ||
    (originStream === DEFAULT_STREAM && head.ref !== null && head.ref !== entry.originRef);
  if (originMoved) {
    throw new SodaError({
      sdMessage: `soda: the origin worktree has moved off the line sidequest ${entry.name} started on (${entry.originStream}).`,
      hint: `Switch back with 'sd stream ${entry.originStream}' before finishing it.`,
    });
  }

  // Nothing to fold: the origin already contains the sidequest tip.
  if (theirs === ours || isAncestor(theirs, ours, ctx.repoRoot)) {
    const outcome = await pruneSidequest(entry, { leaseTip: theirs, mergedCommit: ours }, ctx.homeDir);
    const { cleanup, reason } = finishCleanup(outcome);
    if (outcome === "leaseFailed") {
      await markFinishing(entry.name, ctx.homeDir);
    }
    return finishResult(entry.name, ours, null, cleanup, reason, bypassCheck);
  }

  let targetRef: string;
  let currentRef: SideRef;
  if (originStream === DEFAULT_STREAM) {
    if (!head.ref) {
      throw new SodaError({
        sdMessage: "soda: the origin worktree is on a detached HEAD, not the default branch.",
        hint: "Finish from the worktree the sidequest was started from.",
      });
    }
    targetRef = head.ref;
    const branch = head.ref.replace(/^refs\/heads\//, "");
    currentRef = { ref: branch, name: branch, kind: "branch", location: "local", current: true, commit: ours };
  } else {
    targetRef = `refs/sd/streams/${originStream}`;
    currentRef = { ref: originStream, name: `stream ${originStream}`, kind: "stream", location: "local", current: true, commit: ours };
  }
  const otherRef: SideRef = {
    ref: entry.stream,
    name: `sidequest ${entry.name}`,
    kind: "stream",
    location: "local",
    current: false,
    commit: theirs,
  };

  const { conflicts } = await recordMerge(ctx, {
    ours,
    theirs,
    origin: "sidequest-finish",
    currentRef,
    otherRef,
    targetRef,
    sidequest: { name: entry.name, stream: entry.stream },
    label: "finish",
    force: false,
    affectedPaths: footprint,
  });

  if (conflicts.length > 0) {
    // Leave the sidequest alive and mark it finishing: the user resolves in the
    // origin worktree, runs 'sd submit', then 'sd sidequest abandon <name>'.
    await markFinishing(entry.name, ctx.homeDir);
    // Nest the conflict list (OUTPUT.md s6) rather than emitting a
    // kind-discriminated flat stream of one summary record plus N path records.
    return structured("sidequest", [
      {
        status: "conflicted",
        name: entry.name,
        stream: entry.stream,
        conflicts: conflicts.map((c) => ({ path: c.path })),
      },
    ]);
  }

  // Clean merge: finalize the 2-parent commit now. The attached-branch guard in
  // finalizeMerge keeps HEAD attached when the target is the default branch.
  const finishDescription = buildFinishSidequestDescription(entry, currentRef.name, theirs, bypassCheck, description);
  await finalizeMerge(ctx, { d: finishDescription });
  const mergeCommit = revParse("HEAD", ctx.repoRoot);

  // Prune under a source lease: the stream-ref delete is a CAS to the tip we
  // merged, so a still-running agent's later commits are never destroyed. A
  // lease failure means the sidequest advanced; keep it finishing for retry. A
  // dir that cannot be removed leaves the entry orphaned (set inside prune), with
  // the merge already committed and folded.
  const outcome = await pruneSidequest(entry, { leaseTip: theirs, mergedCommit: mergeCommit }, ctx.homeDir);
  const { cleanup, reason } = finishCleanup(outcome);
  if (outcome === "leaseFailed") {
    await markFinishing(entry.name, ctx.homeDir);
  }
  return finishResult(entry.name, mergeCommit, [ours, theirs], cleanup, reason, bypassCheck);
}

/** Mark a sidequest `finishing`: a conflicted or lease-failed finish awaiting resolve + submit. */
async function markFinishing(name: string, homeDir: string): Promise<void> {
  await mutateGlobalSidequests(homeDir, (s) => {
    if (s.sidequests[name]) {
      s.sidequests[name].state = "finishing";
    }
  });
}

async function markRefreshed(name: string, baseSha: string, homeDir: string): Promise<void> {
  await mutateGlobalSidequests(homeDir, (s) => {
    if (s.sidequests[name]) {
      s.sidequests[name].baseSha = baseSha;
      s.sidequests[name].state = "active";
    }
  });
}

function sidequestContext(ctx: SdContext, entry: SidequestEntry): SdContext {
  return {
    ...ctx,
    repoRoot: entry.path,
    workspaceDir: repoWorkspaceDir(entry.repoRoot),
    wtName: entry.wtName,
  };
}

async function abandonSidequest(name: string | undefined, force: boolean, homeDir: string, owner: string | undefined, mainRepoRoot: string | null): Promise<ResultSet> {
  const registry = readGlobalSidequests(homeDir);
  const all = Object.values(registry.sidequests);
  const hereIdentity = mainRepoRoot ? tryRepoIdentity(mainRepoRoot) : null;
  const scoped = mainRepoRoot
    ? (hereIdentity ? all.filter((entry) => belongsToRepo(entry, hereIdentity)) : [])
    : all;
  const matches = owner && !name ? scoped.filter((entry) => entry.owner === owner) : name ? [registry.sidequests[name]] : [];

  if (owner && !name) {
    if (matches.length === 0) {
      throw new SodaError({ sdMessage: `soda: no sidequests found for owner ${owner}.`, hint: "Run 'sd sidequest' to list sidequests." });
    }
    const rs = new ResultSet("sidequest");
    const safeMatches = [...matches].sort((a, b) => a.name.localeCompare(b.name));
    for (const entry of safeMatches) {
      if (!force) {
        await assertSidequestClean(entry, "abandon");
      }
      const outcome = await pruneSidequest(entry, { leaseTip: null, mergedCommit: null }, homeDir);
      if (outcome === "orphaned") {
        rs.addRecord(
          [
            { tag: "status", value: "orphaned" },
            { tag: "name", value: entry.name },
            { tag: "owner", value: entry.owner ?? null },
          ],
          `Abandoned sidequest ${entry.name}; its directory could not be removed and will be reclaimed later.`,
        );
      } else {
        rs.addRecord(
          [
            { tag: "status", value: "abandoned" },
            { tag: "name", value: entry.name },
            { tag: "owner", value: entry.owner ?? null },
          ],
          `Abandoned sidequest ${entry.name}.`,
        );
      }
    }
    return rs;
  }

  requireName("abandon", name);
  const currentName = name!;

  const entry = currentName ? registry.sidequests[currentName] : undefined;
  if (!entry) {
    throw new SodaError({ sdMessage: `soda: no such sidequest ${currentName}.`, hint: "Run 'sd sidequest' to list sidequests." });
  }
  if (!force) {
    await assertSidequestClean(entry, "abandon");
  }
  const outcome = await pruneSidequest(entry, { leaseTip: null, mergedCommit: null }, homeDir);

  const rs = new ResultSet("sidequest");
  if (outcome === "orphaned") {
    rs.addRecord(
      [{ tag: "status", value: "orphaned" }, { tag: "name", value: currentName }],
      `Abandoned sidequest ${currentName}; its directory could not be removed and will be reclaimed later.`,
    );
  } else {
    rs.addRecord([{ tag: "status", value: "abandoned" }, { tag: "name", value: currentName }], `Abandoned sidequest ${currentName}.`);
  }
  return rs;
}

function sidequestByName(ctx: SdContext, name: string, state: SidequestEntry["state"]): SidequestEntry {
  const here = mainRepoRootOf(ctx.repoRoot);
  const hereIdentity = repoIdentity(here);
  const hit = readGlobalSidequests(ctx.homeDir).sidequests[name];
  if (!hit || !belongsToRepo(hit, hereIdentity) || hit.state !== state) {
    throw new SodaError({
      sdMessage: "soda: could not find the sidequest for this finish transaction.",
      hint: "Run 'sd sidequest diagnose' to inspect sidequest state.",
    });
  }
  return hit;
}

export function sidequestNameForTransaction(ctx: SdContext, txn: { sidequest?: { name: string }; targetRef: string; incomingCommit: string }, state: SidequestEntry["state"]): string {
  if (txn.sidequest) {
    sidequestByName(ctx, txn.sidequest.name, state);
    return txn.sidequest.name;
  }
  const here = mainRepoRootOf(ctx.repoRoot);
  const hereIdentity = repoIdentity(here);
  const hit = Object.values(readGlobalSidequests(ctx.homeDir).sidequests).find((entry) => {
    if (!belongsToRepo(entry, hereIdentity) || entry.state !== state) {
      return false;
    }
    return `refs/sd/streams/${entry.stream}` === txn.targetRef || safeStreamTip(entry) === txn.incomingCommit;
  });
  if (!hit) {
    throw new SodaError({
      sdMessage: "soda: could not find the sidequest for this transaction.",
      hint: "Run 'sd sidequest diagnose' to inspect sidequest state.",
    });
  }
  return hit.name;
}

export async function completeSidequestRefreshAfterContinue(ctx: SdContext, sidequestName: string, baseSha: string): Promise<void> {
  const entry = sidequestByName(ctx, sidequestName, "active");
  await markRefreshed(entry.name, baseSha, ctx.homeDir);
}

export async function completeSidequestRefreshAfterMerge(
  ctx: SdContext,
  txn: { sidequest?: { name: string }; targetRef: string; incomingCommit: string },
): Promise<void> {
  const sidequestName = sidequestNameForTransaction(ctx, txn, "active");
  await completeSidequestRefreshAfterContinue(ctx, sidequestName, txn.incomingCommit);
}

export async function reactivateSidequestFinishAfterAbort(ctx: SdContext, sidequestName: string): Promise<void> {
  const entry = sidequestByName(ctx, sidequestName, "finishing");
  await mutateGlobalSidequests(ctx.homeDir, (s) => {
    const current = s.sidequests[entry.name];
    if (current) {
      current.state = "active";
    }
  });
}

export async function completeSidequestFinishAfterContinue(
  ctx: SdContext,
  sidequestName: string,
  leaseTip: string,
  mergeCommit: string,
): Promise<{ name: string; pruned: boolean }> {
  const entry = sidequestByName(ctx, sidequestName, "finishing");
  const outcome = await pruneSidequest(entry, { leaseTip, mergedCommit: mergeCommit }, ctx.homeDir);
  if (outcome === "leaseFailed") {
    await markFinishing(entry.name, ctx.homeDir);
    return { name: entry.name, pruned: false };
  }
  return { name: entry.name, pruned: outcome === "removed" };
}

/** Whether the origin repo of an entry still exists on disk. */
function repoPresent(entry: SidequestEntry): boolean {
  return fs.existsSync(path.join(entry.repoRoot, ".git"));
}

/** Refuse if the sidequest worktree holds uncommitted or mid-merge state. */
/** The human-readable origin label used in the finish merge commit subject. */
function originRefLabel(entry: SidequestEntry): string {
  if (entry.originStream === DEFAULT_STREAM) {
    return entry.originRef.replace(/^refs\/heads\//, "");
  }
  return `stream ${entry.originStream}`;
}

function collectFilesUnder(repoRoot: string, rel: string): string[] {
  const abs = path.join(repoRoot, rel);
  let stat: ReturnType<typeof fs.lstatSync>;
  try {
    stat = fs.lstatSync(abs);
  } catch {
    return [];
  }
  if (stat.isSymbolicLink()) {
    return [rel];
  }
  if (!stat.isDirectory()) {
    return [rel];
  }
  const out: string[] = [];
  for (const name of fs.readdirSync(abs)) {
    out.push(...collectFilesUnder(repoRoot, `${rel}/${name}`));
  }
  return out;
}

function dirtyPorcelainPaths(repoRoot: string, porcelain: string): string[] {
  const out: string[] = [];
  let i = 0;
  while (i < porcelain.length) {
    const nul = porcelain.indexOf("\0", i);
    if (nul < 0) {
      break;
    }
    const entry = porcelain.slice(i, nul);
    i = nul + 1;
    if (!entry) {
      continue;
    }
    const xy = entry.slice(0, 2);
    const rel = entry.slice(3).split("\\").join("/");
    if (!rel || rel.includes(" -> ")) {
      continue;
    }
    if (xy === "??") {
      out.push(...collectFilesUnder(repoRoot, rel.replace(/\/+$/, "")));
    } else {
      out.push(rel);
    }
  }
  return out;
}

function pathPrefixes(rel: string): string[] {
  const normalized = normalizePath(rel);
  if (!normalized || normalized === ".") {
    return [];
  }
  const parts = normalized.split("/").filter(Boolean);
  const prefixes: string[] = [];
  let prefix = "";
  for (const part of parts) {
    prefix = prefix ? `${prefix}/${part}` : part;
    prefixes.push(prefix);
  }
  return prefixes;
}

function pathsCollide(a: string, b: string): boolean {
  const aPrefixes = new Set(pathPrefixes(a));
  const bPrefixes = new Set(pathPrefixes(b));
  for (const prefix of aPrefixes) {
    if (bPrefixes.has(prefix)) {
      return true;
    }
  }
  return false;
}

// Refuse a from-origin finish when the origin worktree carries real uncommitted
// changes: the fold writes into that worktree, so folding over them would lose
// work. Stale clean-index artifacts (path bytes equal HEAD) are not real dirt.
function assertOriginClean(originWorktree: string, name: string, footprint?: Set<string>): void {
  const status = pal.index.statusFull(originWorktree);
  if (status.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: could not inspect the origin worktree at ${originWorktree}: ${status.stderr.trim()}`,
    });
  }
  if (status.stdout.trim().length > 0 && !allDirtyPathsEqualHead(originWorktree, status.stdout)) {
    const dirtyPaths = dirtyPorcelainPaths(originWorktree, status.stdout).filter((rel) => !pathEqualsHead(originWorktree, rel));
    const collides = footprint
      ? dirtyPaths.some((rel) => [...footprint].some((candidate) => pathsCollide(rel, candidate)))
      : dirtyPaths.length > 0;
    if (collides) {
      throw new SodaError({
        sdMessage: `soda: the origin worktree has uncommitted changes; finishing sidequest ${name} would fold over them.`,
        hint: footprint
          ? "Commit or revert them in the origin worktree, then finish the sidequest."
          : "Commit or revert them in the origin worktree, then finish the sidequest. Rerun from the origin worktree to preserve unrelated changes.",
      });
    }
  }
}

// Fold a sidequest from inside its own worktree. There is no origin worktree
// checked out here, so the merge is computed at object level over a scratch
// index and committed directly; the origin ref advances by CAS from the tip we
// merged. A real content overlap cannot be resolved without a worktree, so it
// keeps the sidequest finishing for resolution from the origin worktree.
async function finishFromInside(
  ctx: SdContext,
  entry: SidequestEntry,
  args: { ours: string; theirs: string; bypassCheck: boolean; description?: string },
): Promise<StructuredResult> {
  const { ours, theirs, bypassCheck, description } = args;
  const scratchIndex = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
  const { tree, conflicts } = await mergeCommits(entry.repoRoot, { base: entry.baseSha, ours, theirs }, scratchIndex);
  if (conflicts.length > 0) {
    await markFinishing(entry.name, ctx.homeDir);
    return structured("sidequest", [
      {
        status: "conflicted",
        name: entry.name,
        stream: entry.stream,
        conflicts: conflicts.map((c) => ({ path: c.path })),
      },
    ]);
  }
  const resolver = new ConfigResolver({ repoRoot: entry.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
  const descriptionText = buildFinishSidequestDescription(entry, originRefLabel(entry), theirs, bypassCheck, description);
  const ct = pal.commit.commitTree(resolver.gitConfigArgs(), tree, descriptionText, [ours, theirs], { cwd: entry.repoRoot });
  if (ct.status !== 0) {
    throw new SodaError({ sdMessage: `soda: failed to record the finish merge commit: ${ct.stderr.trim()}` });
  }
  const mergeCommit = ct.stdout.trim();
  // CAS from the tip we merged: a concurrent origin advance fails loudly rather
  // than being silently overwritten.
  updateRefCas(entry.originRef, mergeCommit, ours, entry.repoRoot);
  // The origin worktree's HEAD now follows the advanced ref, but its files are
  // still the pre-finish `ours` checkout. Record a marker, then sync the origin
  // worktree to the fold right here, in this same process. Deferring the sync to
  // "the next command in the origin worktree" is unsafe: that command may run an
  // older sd binary that predates the reconciler, so the marker is never
  // consumed and auto-discovery reads the stale files as a reverse edit whose
  // submit folds the merge back out. Syncing synchronously makes finish
  // self-contained and independent of the origin worktree's binary version. The
  // marker still guards the case where the origin worktree holds genuine
  // uncommitted work: refreshStaleCheckout then throws loudly and keeps the
  // marker so a retry after the user resolves it still refreshes.
  await mutateState(ctx.workspaceDir, entry.originWtName, (s) => {
    s.staleCheckout = { from: ours, to: mergeCommit };
  });
  await refreshStaleCheckout(ctx.workspaceDir, entry.originWtName, entry.repoRoot);
  const outcome = await pruneSidequest(entry, { leaseTip: theirs, mergedCommit: mergeCommit, worktree: "hollow" }, ctx.homeDir);
  const { cleanup, reason } = finishCleanup(outcome);
  if (outcome === "leaseFailed") {
    await markFinishing(entry.name, ctx.homeDir);
  }
  return finishResult(entry.name, mergeCommit, [ours, theirs], cleanup, reason, bypassCheck);
}

async function assertSidequestClean(entry: SidequestEntry, verb: string): Promise<void> {
  // Nothing on disk to lose: a worktree that is already gone cannot strand work.
  if (!fs.existsSync(entry.path)) {
    return;
  }
  // Check the sidequest worktree's ACTUAL git state, not soda's pending.json:
  // auto-discovery only runs for the worktree a command runs in, so raw edits
  // made in the sidequest are invisible in pending.json until an sd command runs
  // there. `git status` is the source of truth and catches them.
  const status = pal.index.statusFull(entry.path);
  if (status.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: could not inspect sidequest ${entry.name} worktree at ${entry.path}: ${status.stderr.trim()}`,
    });
  }
  if (status.stdout.trim().length > 0) {
    await healStaleCleanIndexEntries(entry.path, status.stdout);
  }
  const healedStatus = pal.index.statusFull(entry.path);
  if (healedStatus.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: could not inspect sidequest ${entry.name} worktree at ${entry.path}: ${healedStatus.stderr.trim()}`,
    });
  }
  if (healedStatus.stdout.trim().length > 0 && !allDirtyPathsEqualHead(entry.path, healedStatus.stdout)) {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} has uncommitted changes.`,
      hint:
        verb === "abandon"
          ? `Finish it, or pass -f to discard the sidequest and its work.`
          : `Submit or revert them inside the sidequest first.`,
    });
  }
  if (!repoPresent(entry)) {
    return;
  }
  const workspaceDir = repoWorkspaceDir(entry.repoRoot);
  if (readConflicts(workspaceDir, entry.wtName).conflicts.length > 0) {
    throw new SodaError({ sdMessage: `soda: sidequest ${entry.name} has unresolved conflicts.` });
  }
  if (mergeTransactionExists(workspaceDir, entry.wtName)) {
    throw new SodaError({ sdMessage: `soda: sidequest ${entry.name} has a merge in progress.` });
  }
}

function allDirtyPathsEqualHead(repoRoot: string, porcelain: string): boolean {
  const paths = dirtyPorcelainPaths(repoRoot, porcelain);
  return paths.length > 0 && paths.every((rel) => pathEqualsHead(repoRoot, rel));
}

async function healStaleCleanIndexEntries(repoRoot: string, porcelain: string): Promise<void> {
  // Only heal PHANTOMS: dirty paths whose worktree already equals HEAD, so the
  // sole fix is settling the stale real-index entry back to HEAD. The shared
  // refresh batches the whole set into one lock-taking write and retries under
  // contention, mirroring submit, so a briefly held index lock cannot leave a
  // phantom behind. Materialize checkout form in-process (smudge) so autocrlf
  // worktrees match HEAD without a per-path `git checkout` spawn.
  const stalePaths = dirtyPorcelainPaths(repoRoot, porcelain).filter((rel) => pathEqualsHead(repoRoot, rel));
  if (stalePaths.length === 0) {
    return;
  }
  await refreshUserIndexFromCommit(repoRoot, "HEAD", stalePaths);
  for (const rel of stalePaths) {
    const blob = lookupBlobAt("HEAD", rel, repoRoot);
    if (blob) {
      writeWorktreeFiltered(repoRoot, rel, { blobSha: blob });
    } else {
      pal.worktree.checkoutPath("HEAD", rel, repoRoot);
    }
  }
}

function pathEqualsHead(repoRoot: string, rel: string): boolean {
  const abs = path.join(repoRoot, rel);
  if (!fs.existsSync(abs)) {
    return false;
  }
  const treeEntry = pal.commit.lsTreePath("HEAD", rel, repoRoot).stdout.trim();
  const match = treeEntry.match(/^\d+ \w+ ([0-9a-f]+)\t/);
  if (!match) {
    return false;
  }
  try {
    return hashObjectForPathNoWrite(fs.readFileSync(abs), repoRoot, rel) === match[1];
  } catch {
    return false;
  }
}

/** Outcome of a prune: the husk was removed, left orphaned, or the lease failed. */
type PruneOutcome = "removed" | "orphaned" | "leaseFailed";

type FinishCleanupResultContract = { cleanup: "pruned" | "orphaned" | "finishing"; reason: string | null };
export function finishCleanup(outcome: PruneOutcome): FinishCleanupResultContract {
  switch (outcome) {
    case "removed":
      return { cleanup: "pruned", reason: null };
    case "orphaned":
      return { cleanup: "orphaned", reason: null };
    case "leaseFailed":
      return { cleanup: "finishing", reason: "stream advanced during finish; sidequest marked finishing, retry sd sidequest finish" };
  }
}

/**
 * Retire a sidequest: delete its stream ref, tear down its soda bookkeeping, and
 * reclaim its worktree directory. Everything is resolved from the entry's
 * `repoRoot` backlink, so prune works the same whether invoked from inside the
 * origin repo (finish) or from anywhere (abandon).
 *
 * When `leaseTip` is set (a finish prune), the stream-ref delete is a CAS to that
 * tip and is done FIRST: if the sidequest advanced past it the delete fails,
 * nothing else is touched, and this returns `leaseFailed` instead of stranding
 * live commits.
 *
 * `worktree` selects how the checkout is reclaimed, always AFTER the fold is
 * durable and never rolling back or throwing on a reclaim failure:
 *   - "remove" (from the origin worktree, or abandon): best-effort remove the
 *     whole directory. A clean removal drops the registry entry and returns
 *     `removed`; a directory that cannot be removed (a process cwd pins it)
 *     leaves the entry `orphaned` with `mergedCommit` recorded, reclaimed later
 *     by `sidequest start` or `sd doctor fix`.
 *   - "hollow" (from inside the sidequest): the process stands in the dir as its
 *     cwd and cannot remove it, so empty the heavy checkout in place, keep the
 *     dir plus its `.git` link, and mark the entry `orphaned`. The dangling husk
 *     is removed by the same later sweep. Keeping the dir lets this command's own
 *     journal capture and a follow-up `sd status` still resolve the worktree.
 *
 * If the origin repo is gone, the worktree dir is best-effort removed and the
 * entry dropped.
 */
async function pruneSidequest(
  entry: SidequestEntry,
  opts: { leaseTip: string | null; mergedCommit: string | null; worktree?: "remove" | "hollow" },
  homeDir: string,
): Promise<PruneOutcome> {
  const worktreeMode = opts.worktree ?? "remove";
  if (!repoPresent(entry)) {
    if (fs.existsSync(entry.path)) {
      fs.rmSync(entry.path, { recursive: true, force: true });
    }
    await mutateGlobalSidequests(homeDir, (s) => {
      delete s.sidequests[entry.name];
    });
    return "removed";
  }

  const repoRoot = entry.repoRoot;
  const workspaceDir = repoWorkspaceDir(repoRoot);

  if (opts.leaseTip) {
    const del = pal.refs.deleteRef(`refs/sd/streams/${entry.stream}`, repoRoot, opts.leaseTip);
    if (del.status !== 0) {
      return "leaseFailed";
    }
  } else {
    pal.refs.deleteRef(`refs/sd/streams/${entry.stream}`, repoRoot);
  }

  // The stream is logically dead now. Tear down soda bookkeeping under the origin
  // repo's `.sd` (always removable) before the physical reclaim attempt.
  fs.rmSync(worktreeDir(workspaceDir, entry.wtName), { recursive: true, force: true });
  await mutateStreams(workspaceDir, (s) => {
    delete s.current[entry.wtName];
    delete s.streams[entry.stream];
  });

  // From inside the sidequest the process cwd pins the dir, so it cannot be
  // removed here: empty the checkout in place to reclaim its disk, keep the dir
  // as a terminal orphaned husk, and let the later sweep remove the empty shell.
  if (worktreeMode === "hollow") {
    hollowWorktreeDir(entry.path);
    await markOrphaned(entry, homeDir, opts.mergedCommit);
    return "orphaned";
  }

  // From the origin worktree (or abandon) the dir is not this process's cwd, so
  // remove it outright. A clean removal drops the entry entirely.
  if (tryRemoveWorktreeDir(repoRoot, entry.path)) {
    await mutateGlobalSidequests(homeDir, (s) => {
      delete s.sidequests[entry.name];
    });
    return "removed";
  }

  // The directory is pinned. Keep the entry as a terminal orphan to reclaim later;
  // do NOT roll back or throw — the merge already happened.
  await markOrphaned(entry, homeDir, opts.mergedCommit);
  return "orphaned";
}

/** Flip an entry to the terminal `orphaned` state, recording the merge commit. */
async function markOrphaned(entry: SidequestEntry, homeDir: string, mergedCommit: string | null): Promise<void> {
  await mutateGlobalSidequests(homeDir, (s) => {
    const e = s.sidequests[entry.name];
    if (e) {
      e.state = "orphaned";
      // Run metadata must not outlive a finished/abandoned fold as a live binding.
      delete e.metadata;
      if (mergedCommit) {
        e.mergedCommit = mergedCommit;
      }
    }
  });
}

function reviewCommandsForCommit(commit: string | null): string[] {
  if (!commit) {
    return ["sd diff -c", "sd vdiff -c", "sd sidequest inspect"];
  }
  return [`sd diff -c ${commit}`, `sd vdiff -c ${commit}`, `sd sidequest inspect ${commit}`];
}

function reviewCommandsForStream(stream: string): string[] {
  return [`sd diff -s ${stream}`, `sd vdiff -s ${stream}`];
}

function buildFinishSidequestDescription(entry: SidequestEntry, currentRefName: string, tip: string, checkBypassed: boolean, description?: string): string {
  const trailerLines = [
    `Sidequest-Name: ${entry.name}`,
    `Sidequest-Base: ${entry.baseSha}`,
    `Sidequest-Tip: ${tip}`,
    `Sidequest-Stream: ${entry.stream}`,
    `Sidequest-Origin-Stream: ${entry.originStream}`,
    `Sidequest-Origin-Ref: ${entry.originRef}`,
  ];
  // Durable audit: a -f fold records the skipped gate on the merge commit
  // itself, so history shows a sidequest finish without passing its check.
  if (checkBypassed) {
    trailerLines.push("Sidequest-Finish-Check: bypassed via -f");
  }
  if (description) {
    return [description, "", ...trailerLines].join("\n");
  }
  return [`Finish sidequest ${entry.name} into ${currentRefName}`, "", ...trailerLines].join("\n");
}

function finishResult(
  name: string,
  commit: string | null,
  parents: [string, string] | null,
  cleanup: "pruned" | "orphaned" | "finishing",
  reason: string | null,
  checkBypassed: boolean,
): StructuredResult {
  // Single mutating result, List shape like submit/pack/undo. `parents` is an
  // explicit array (never a cardinality-varying scalar, OUTPUT.md s7); it is the
  // two merged tips, or empty when there was nothing to fold.
  const mergeCommit = commit ?? "";
  return structured("sidequest", [
    {
      status: "finished",
      name,
      commit,
      parents: parents ?? [],
      cleanup,
      reason,
      finishCheck: { bypassed: checkBypassed },
      receipt: {
        mergeCommit,
        parents: parents ?? [],
        reviewCommands: reviewCommandsForCommit(commit),
      },
    },
  ]);
}
