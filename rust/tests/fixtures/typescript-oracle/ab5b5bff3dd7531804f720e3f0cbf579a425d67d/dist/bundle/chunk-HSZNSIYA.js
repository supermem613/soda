import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  assertSidequestsEnabledForRepo,
  sidequestsEnabledForRepo
} from "./chunk-IELYTNOY.js";
import {
  applyMetadataMutation,
  hollowWorktreeDir,
  metadataFieldForWrite,
  metadataForEmit,
  metadataFromAssignments,
  parseMetadataAssignment,
  readSidequestMetadata,
  reclaimRegisteredOrphanedSidequests,
  resolveSidequestRoot,
  sweepOrphanedSidequests,
  tryRemoveWorktreeDir
} from "./chunk-KXGLHKM5.js";
import {
  ensureRepoIdentity,
  repoIdentity,
  sameRepoIdentity,
  tryRepoIdentity
} from "./chunk-FUS2ZEMR.js";
import {
  foldFootprint,
  recordMerge
} from "./chunk-QBFXJRAR.js";
import {
  finalizeMerge,
  refreshUserIndexFromCommit
} from "./chunk-AYY57MDC.js";
import {
  mergeTransactionExists
} from "./chunk-XKYPAPXZ.js";
import {
  readConflicts
} from "./chunk-M3UCV6DB.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  ConfigResolver,
  readRecords,
  refreshStaleCheckout,
  runCommand,
  runGlobalCommand
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_STREAM,
  currentStream,
  hashObjectForPathNoWrite,
  isAncestor,
  isValidPendingClName,
  journalDir,
  legacyRepoSidequestsPath,
  lookupBlobAt,
  mergeCommits,
  mutateGlobalSidequests,
  mutateState,
  mutateStreams,
  normalizePath,
  pal,
  profileSidequestsRoot,
  readGlobalSidequests,
  readLegacyRepoSidequests,
  readStreams,
  recordTipHistory,
  remoteRefTip,
  revListCount,
  revParse,
  reviewRef,
  updateRefCas,
  writeWorktreeFiltered
} from "./chunk-EV4QPXXP.js";
import {
  mainGitDir,
  readHeadDirect,
  repoWorkspaceDir,
  runCheck,
  runSetup,
  scratchIndexPath,
  worktreeDir,
  worktreeName
} from "./chunk-5OFI3CXK.js";
import {
  SodaError,
  invalidPendingClName
} from "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  formatRawError,
  structured
} from "./chunk-RV4J47W2.js";
import {
  isObjectOrNull,
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/commands/sidequest.ts
import path4 from "node:path";

// src/sidequest/migrate.ts
import path from "node:path";
function isInside(child, parent) {
  const rel = path.relative(parent, child);
  return rel === "" || !rel.startsWith("..") && !path.isAbsolute(rel);
}
function tryRelocateWorktree(mainRepoRoot, entry, homeDir) {
  const root = profileSidequestsRoot(homeDir);
  const target = path.join(root, entry.name);
  if (path.resolve(entry.path) === path.resolve(target)) {
    return entry.path;
  }
  const oldExists = fs.existsSync(entry.path);
  const targetExists = fs.existsSync(target);
  if (!oldExists && targetExists) {
    return target;
  }
  if (!oldExists) {
    return entry.path;
  }
  if (isInside(process.cwd(), entry.path)) {
    return entry.path;
  }
  if (targetExists) {
    return entry.path;
  }
  fs.mkdirSync(root, { recursive: true });
  const mv = pal.worktree.move(entry.path, target, mainRepoRoot);
  if (mv.status !== 0) {
    return entry.path;
  }
  return target;
}
function writeJsonAtomic(p, value) {
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}
async function migrateRepoSidequests(repoRoot, workspaceDir, homeDir) {
  const legacy = readLegacyRepoSidequests(workspaceDir);
  if (!legacy) {
    return;
  }
  const mainRepoRoot = path.dirname(mainGitDir(repoRoot));
  const identity = String(ensureRepoIdentity(mainRepoRoot));
  const existing = readGlobalSidequests(homeDir).sidequests;
  const folded = {};
  const remaining = {};
  for (const [name, e] of Object.entries(legacy)) {
    if (existing[name]) {
      remaining[name] = e;
      continue;
    }
    const relocatedPath = tryRelocateWorktree(mainRepoRoot, e, homeDir);
    folded[name] = { ...e, repoRoot: mainRepoRoot, repoIdentity: identity, path: relocatedPath };
  }
  if (Object.keys(folded).length > 0) {
    await mutateGlobalSidequests(homeDir, (g) => {
      for (const [name, entry] of Object.entries(folded)) {
        if (g.sidequests[name]) {
          remaining[name] = legacy[name];
        } else {
          g.sidequests[name] = entry;
        }
      }
    });
  }
  const legacyPath = legacyRepoSidequestsPath(workspaceDir);
  if (Object.keys(remaining).length === 0) {
    fs.rmSync(legacyPath, { force: true });
  } else {
    writeJsonAtomic(legacyPath, { version: 1, sidequests: remaining });
  }
}

// src/sidequest/setup.ts
import path3 from "node:path";

// src/workspace/ecosystem.ts
import path2 from "node:path";
function detectSetupPlan(worktreePath) {
  const rushJsonPath = path2.join(worktreePath, "rush.json");
  if (fs.existsSync(rushJsonPath)) {
    return {
      manager: "rush",
      installArgs: ["install"],
      hintOnly: true,
      viaCorepack: false,
      reason: "Rush monorepo detected; run 'rush install' or 'rush update' manually (too heavy to auto-run)."
    };
  }
  const packageJsonPath = path2.join(worktreePath, "package.json");
  if (!fs.existsSync(packageJsonPath)) {
    return null;
  }
  let packageJson;
  try {
    const packageJsonContents = fs.readFileSync(packageJsonPath, "utf8");
    packageJson = /* SAFETY: asserted as { packageManager?: unknown }. */
    JSON.parse(packageJsonContents);
  } catch {
    packageJson = void 0;
  }
  if (packageJson && isRuntimeString(packageJson.packageManager)) {
    const packageManager = packageJson.packageManager;
    if (packageManager.startsWith("yarn@")) {
      return {
        manager: "yarn",
        installArgs: ["install", "--immutable"],
        hintOnly: false,
        viaCorepack: true,
        reason: "packageManager field: yarn"
      };
    }
    if (packageManager.startsWith("pnpm@")) {
      return {
        manager: "pnpm",
        installArgs: ["install", "--frozen-lockfile"],
        hintOnly: false,
        viaCorepack: true,
        reason: "packageManager field: pnpm"
      };
    }
    if (packageManager.startsWith("npm@")) {
      const hasNpmLockfile = fs.existsSync(path2.join(worktreePath, "package-lock.json")) || fs.existsSync(path2.join(worktreePath, "npm-shrinkwrap.json"));
      return {
        manager: "npm",
        installArgs: hasNpmLockfile ? ["ci", "--no-audit", "--no-fund"] : ["install", "--no-audit", "--no-fund"],
        hintOnly: false,
        viaCorepack: true,
        reason: "packageManager field: npm"
      };
    }
  }
  if (fs.existsSync(path2.join(worktreePath, "pnpm-lock.yaml"))) {
    return {
      manager: "pnpm",
      installArgs: ["install", "--frozen-lockfile"],
      hintOnly: false,
      viaCorepack: false,
      reason: "pnpm-lock.yaml"
    };
  }
  if (fs.existsSync(path2.join(worktreePath, "yarn.lock"))) {
    return {
      manager: "yarn",
      installArgs: ["install", "--immutable"],
      hintOnly: false,
      viaCorepack: false,
      reason: "yarn.lock"
    };
  }
  if (fs.existsSync(path2.join(worktreePath, "package-lock.json")) || fs.existsSync(path2.join(worktreePath, "npm-shrinkwrap.json"))) {
    return {
      manager: "npm",
      installArgs: ["ci", "--no-audit", "--no-fund"],
      hintOnly: false,
      viaCorepack: false,
      reason: "package-lock.json"
    };
  }
  return {
    manager: "npm",
    installArgs: ["install", "--no-audit", "--no-fund"],
    hintOnly: false,
    viaCorepack: false,
    reason: "package.json only"
  };
}
var NPM_NO_TEST_STUB = 'echo "Error: no test specified" && exit 1';
function detectCheckPlan(worktreePath) {
  if (fs.existsSync(path2.join(worktreePath, "rush.json"))) {
    return null;
  }
  const packageJsonPath = path2.join(worktreePath, "package.json");
  if (!fs.existsSync(packageJsonPath)) {
    return null;
  }
  let packageJson;
  try {
    const packageJsonContents = fs.readFileSync(packageJsonPath, "utf8");
    packageJson = /* SAFETY: asserted as { scripts?: { test?: unknown } }. */
    JSON.parse(packageJsonContents);
  } catch {
    return null;
  }
  const testScript = packageJson?.scripts?.test;
  if (!isRuntimeString(testScript) || testScript.trim().length === 0) {
    return null;
  }
  if (testScript.trim() === NPM_NO_TEST_STUB) {
    return null;
  }
  const setup = detectSetupPlan(worktreePath);
  if (!setup) {
    return null;
  }
  return {
    manager: setup.manager,
    runArgs: ["run", "test"],
    reason: "scripts.test"
  };
}

// src/sidequest/setup.ts
function nodeVersionWarning(worktreePath) {
  for (const file of [".nvmrc", ".node-version"]) {
    const p = path3.join(worktreePath, file);
    if (!fs.existsSync(p)) {
      continue;
    }
    let requested;
    try {
      requested = fs.readFileSync(p, "utf8").trim();
    } catch {
      return void 0;
    }
    const wantMajor = requested.replace(/^v/, "").split(".")[0];
    const haveMajor = process.version.replace(/^v/, "").split(".")[0];
    if (wantMajor && wantMajor !== haveMajor) {
      return `${file} requests node ${requested} but the running node is ${process.version}; install may misbehave.`;
    }
    return void 0;
  }
  return void 0;
}
function isYarnBerryWorkspace(worktreePath) {
  const packageJsonPath = path3.join(worktreePath, "package.json");
  if (fs.existsSync(packageJsonPath)) {
    try {
      const packageJson = (
        /* SAFETY: asserted as { packageManager?: unknown }. */
        JSON.parse(fs.readFileSync(packageJsonPath, "utf8"))
      );
      if (isRuntimeString(packageJson.packageManager)) {
        const version = packageJson.packageManager.replace(/^yarn@/, "");
        const major = Number.parseInt(version.split(".")[0] ?? "", 10);
        if (Number.isInteger(major) && major >= 2) {
          return true;
        }
      }
    } catch {
    }
  }
  return fs.existsSync(path3.join(worktreePath, ".yarnrc.yml")) || fs.existsSync(path3.join(worktreePath, ".yarn"));
}
function hasYarnWorkspaceTools(worktreePath) {
  const yarnrcPath = path3.join(worktreePath, ".yarnrc.yml");
  if (fs.existsSync(yarnrcPath)) {
    try {
      const yarnrc = fs.readFileSync(yarnrcPath, "utf8");
      if (yarnrc.includes("plugin-workspace-tools")) {
        return true;
      }
    } catch {
    }
  }
  return fs.existsSync(path3.join(worktreePath, ".yarn", "plugins", "@yarnpkg", "plugin-workspace-tools.cjs"));
}
function scopedSetupPlan(worktreePath, plan, options) {
  if (!options.sparse || !options.sparsePaths || options.sparsePaths.length === 0) {
    return null;
  }
  if (plan.manager !== "yarn" || !isYarnBerryWorkspace(worktreePath)) {
    return null;
  }
  if (!hasYarnWorkspaceTools(worktreePath)) {
    return void 0;
  }
  const focusedArgs = ["workspaces", "focus", ...options.sparsePaths];
  if (plan.viaCorepack) {
    return {
      tool: "corepack",
      args: [plan.manager, ...focusedArgs],
      command: `corepack ${plan.manager} ${focusedArgs.join(" ")}`,
      manager: plan.manager
    };
  }
  return {
    tool: plan.manager,
    args: focusedArgs,
    command: `${plan.manager} ${focusedArgs.join(" ")}`,
    manager: plan.manager
  };
}
function runSidequestSetup(worktreePath, mode, options = {}) {
  const runSetupCommand = options.runSetup ?? runSetup;
  if (mode === "off") {
    return { status: "skipped", reason: "sidequest.setup is off" };
  }
  const plan = detectSetupPlan(worktreePath);
  if (!plan) {
    if (mode === "install") {
      return { status: "failed", reason: "sidequest.setup=install but no supported Node project was detected" };
    }
    return { status: "skipped", reason: "no supported Node project detected" };
  }
  const nodeWarning = nodeVersionWarning(worktreePath);
  if (plan.hintOnly) {
    return { status: "skipped", reason: plan.reason, manager: plan.manager, hint: `${plan.manager} ${plan.installArgs.join(" ")}`, nodeWarning };
  }
  const scoped = scopedSetupPlan(worktreePath, plan, options);
  if (scoped === void 0) {
    return {
      status: "failed",
      reason: "sparse Yarn Berry workspace requires @yarnpkg/plugin-workspace-tools for yarn workspaces focus",
      manager: "yarn",
      command: `yarn workspaces focus ${options.sparsePaths?.join(" ") ?? ""}`.trim(),
      nodeWarning
    };
  }
  if (scoped === null) {
    const defaultTool = plan.viaCorepack ? "corepack" : plan.manager;
    const defaultArgs = plan.viaCorepack ? [plan.manager, ...plan.installArgs] : plan.installArgs;
    const defaultCommand = `${defaultTool} ${defaultArgs.join(" ")}`;
    let result2;
    try {
      result2 = runSetupCommand(defaultTool, defaultArgs, worktreePath);
    } catch (err) {
      return { status: "failed", reason: err instanceof Error ? err.message : String(err), manager: plan.manager, command: defaultCommand, nodeWarning };
    }
    if (result2.status === 0) {
      return { status: "installed", reason: plan.reason, manager: plan.manager, command: defaultCommand, nodeWarning };
    }
    if (result2.status === 124) {
      return { status: "failed", reason: "dependency install timed out", manager: plan.manager, command: defaultCommand, nodeWarning };
    }
    return { status: "failed", reason: result2.stderr.trim() || `install exited ${result2.status}`, manager: plan.manager, command: defaultCommand, nodeWarning };
  }
  const { tool, args, command, manager } = scoped;
  let result;
  try {
    result = runSetupCommand(tool, args, worktreePath);
  } catch (err) {
    return { status: "failed", reason: err instanceof Error ? err.message : String(err), manager, command, nodeWarning };
  }
  if (result.status === 0) {
    return { status: "installed", reason: plan.reason, manager, command, nodeWarning };
  }
  if (result.status === 124) {
    return { status: "failed", reason: "dependency install timed out", manager, command, nodeWarning };
  }
  return { status: "failed", reason: result.stderr.trim() || `install exited ${result.status}`, manager, command, nodeWarning };
}
function truncateCheckOutput(text) {
  const cap = 4e3;
  const trimmed = text.trim();
  return trimmed.length > cap ? trimmed.slice(-cap) : trimmed;
}
function finishCheckTimeoutMs(tool, args) {
  const longRunningNpmScript = tool === "npm" && args[0] === "run" && (args[1] === "perf-gate" || args[1] === "ci");
  return longRunningNpmScript ? 18e5 : 6e5;
}
function runSidequestCheck(worktreePath, configured) {
  if (!configured || configured === "off") {
    return { status: "skipped", reason: "sidequest.finishCheck is off" };
  }
  let tool;
  let args;
  let manager;
  if (configured === "auto") {
    const plan = detectCheckPlan(worktreePath);
    if (!plan) {
      return { status: "skipped", reason: "no test script detected" };
    }
    tool = plan.manager;
    args = plan.runArgs;
    manager = plan.manager;
  } else {
    const tokens = configured.trim().split(/\s+/);
    tool = tokens[0];
    args = tokens.slice(1);
  }
  const command = [tool, ...args].join(" ");
  const started = Date.now();
  const result = runCheck(tool, args, worktreePath, finishCheckTimeoutMs(tool, args));
  const durationMs = Date.now() - started;
  if (result.status === 0) {
    return { status: "passed", reason: "finish check passed", command, manager, exitCode: 0, timedOut: false, durationMs };
  }
  const timedOut = result.status === 124;
  return {
    status: "failed",
    reason: timedOut ? "finish check timed out" : `finish check exited with code ${result.status}`,
    command,
    manager,
    exitCode: result.status,
    timedOut,
    durationMs,
    stdout: truncateCheckOutput(result.stdout),
    stderr: truncateCheckOutput(result.stderr)
  };
}
function planSidequestCheck(worktreePath, configured) {
  if (!configured || configured === "off") {
    return { configured: false, mode: "off", command: null, cwd: worktreePath };
  }
  if (configured === "auto") {
    const plan = detectCheckPlan(worktreePath);
    return {
      configured: true,
      mode: "auto",
      command: plan ? [plan.manager, ...plan.runArgs].join(" ") : null,
      cwd: worktreePath
    };
  }
  return { configured: true, mode: "explicit", command: configured.trim(), cwd: worktreePath };
}

// src/commands/sidequest.ts
var WINDOWS_MAX_PATH = 260;
var WINDOWS_SHORT_SIDEQUEST_ROOT = "s";
var DISABLED_STATE_ADVANCING_VERBS = /* @__PURE__ */ new Set(["start", "finish", "refresh", "recover"]);
function registerSidequest(globals) {
  return async (op, name, cmdOpts) => {
    const verb = op ?? "";
    const owner = cmdOpts.owner ?? parseOwnerFromArgv(process.argv);
    const all = Boolean(cmdOpts.all) || parseAllFromArgv(process.argv);
    const sparsePathsOpt = verb === "start" ? cmdOpts.sparse ?? parseSparsePathsFromArgv(process.argv) : void 0;
    const metadataPairsOpt = verb === "start" ? [...cmdOpts.metadata ?? [], ...parseMetadataPairsFromArgv(process.argv)] : void 0;
    if (verb === "") {
      const io = globals.host ?? productionHost;
      io.out(
        formatRawError(
          "sidequest",
          "soda: missing required argument 'op'.",
          "Run 'sd help sidequest' for usage.",
          {
            missingParameter: "op",
            schema: "sd schema sidequest"
          }
        )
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
          return startSidequest(ctx, name, cmdOpts.root, cmdOpts.setup, owner, sparsePathsOpt, cmdOpts.fromStream, metadataPairsOpt);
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
      });
    }
    if (verb === "history") {
      return runCommand("sidequest", globals, async (ctx) => runWithDisabledState(
        !sidequestsEnabledForRepo(ctx),
        () => historySidequests(ctx)
      ));
    }
    if (verb === "inspect") {
      return runCommand("sidequest", globals, async (ctx) => runWithDisabledState(
        !sidequestsEnabledForRepo(ctx),
        () => inspectSidequest(ctx, name)
      ));
    }
    if (verb === "review") {
      return runCommand("sidequest", globals, async (ctx) => runWithDisabledState(
        !sidequestsEnabledForRepo(ctx),
        () => reviewSidequest(ctx, name)
      ));
    }
    return runGlobalCommand("sidequest", globals, async (gctx) => {
      const preMigrationTargetRepoRoot = gctx.repoRoot ?? (name ? readGlobalSidequests(gctx.homeDir).sidequests[name]?.repoRoot : void 0);
      if (verb === "recover" && preMigrationTargetRepoRoot && !sidequestsEnabledForRepo({ repoRoot: preMigrationTargetRepoRoot, homeDir: gctx.homeDir })) {
        assertSidequestsEnabledForRepo({ repoRoot: preMigrationTargetRepoRoot, homeDir: gctx.homeDir });
      }
      if (gctx.repoRoot) {
        await migrateRepoSidequests(gctx.repoRoot, repoWorkspaceDir(gctx.repoRoot), gctx.homeDir);
      }
      const targetRepoRoot = preMigrationTargetRepoRoot ?? (name ? readGlobalSidequests(gctx.homeDir).sidequests[name]?.repoRoot : void 0);
      const disabled = targetRepoRoot && fs.existsSync(path4.join(targetRepoRoot, ".git")) ? !sidequestsEnabledForRepo({ repoRoot: targetRepoRoot, homeDir: gctx.homeDir }) : false;
      switch (verb) {
        case "list":
          return runWithDisabledState(disabled, () => listSidequests(gctx, owner));
        case "metadata":
          requireName(verb, name);
          return runWithDisabledState(disabled, () => updateSidequestMetadataCommand(gctx, name, cmdOpts));
        case "abandon":
          return runWithDisabledState(
            disabled,
            () => abandonSidequest(name, Boolean(cmdOpts.force ?? cmdOpts.f), gctx.homeDir, owner, gctx.mainRepoRoot)
          );
        case "path": {
          requireName(verb, name);
          return runWithDisabledState(disabled, () => pathSidequest(name, gctx.homeDir));
        }
        case "diagnose":
          return runWithDisabledState(disabled, () => diagnoseSidequests(gctx, name));
        case "recover":
          requireName(verb, name);
          return recoverSidequest(name, cmdOpts.to, gctx.homeDir);
        case "reclaim":
          return runWithDisabledState(disabled, () => reclaimSidequests(name, gctx));
        default:
          throw new SodaError({
            sdMessage: verb === "sync" ? "soda: unknown sidequest sync subcommand." : `soda: unknown 'sd sidequest' subcommand '${verb}'.`,
            hint: "Use: sd sidequest start <name> | sd sidequest list | sd sidequest metadata <name> | sd sidequest diagnose [<name>] | sd sidequest finish [<name>] | sd sidequest refresh [<name>] | sd sidequest status [<name>] | sd sidequest close [<name>] | sd sidequest history | sd sidequest inspect <mergeCommit|name> | sd sidequest review <name|mergeCommit> | sd sidequest abandon <name> | sd sidequest path <name> | sd sidequest reclaim [<name>]. Use ordinary 'sd sync' inside bound sidequests for remote updates."
          });
      }
    }, (gctx) => globalSidequestMutationRepoRoots(verb, name, owner, gctx));
  };
}
function globalSidequestMutationRepoRoots(verb, name, owner, gctx) {
  if (verb !== "abandon" && verb !== "recover" && verb !== "reclaim") {
    return [];
  }
  const entries = Object.values(readGlobalSidequests(gctx.homeDir).sidequests);
  if (name) {
    const entry = entries.find((candidate) => candidate.name === name);
    return entry ? [entry.repoRoot] : [];
  }
  const hereIdentity = gctx.mainRepoRoot ? tryRepoIdentity(gctx.mainRepoRoot) : null;
  return entries.filter((entry) => !owner || entry.owner === owner).filter((entry) => !gctx.mainRepoRoot || hereIdentity !== null && belongsToRepo(entry, hereIdentity)).map((entry) => entry.repoRoot);
}
function assertSidequestsEnabled(ctx) {
  assertSidequestsEnabledForRepo(ctx);
}
function addDisabledState(result) {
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
    const data = result.data.length === 0 ? [{ enabled: false }] : result.data.map((item) => isObjectOrNull(item) && item !== null && !Array.isArray(item) ? { enabled: false, ...item } : { enabled: false, value: item });
    return structured(result.command, data);
  }
  if (isObjectOrNull(result.data) && result.data !== null) {
    return structured(result.command, { enabled: false, ...result.data });
  }
  return structured(result.command, { enabled: false, value: result.data });
}
async function runWithDisabledState(disabled, operation) {
  try {
    const result = await operation();
    return disabled ? addDisabledState(result) : result;
  } catch (error) {
    if (!disabled || !(error instanceof SodaError)) {
      throw error;
    }
    const existingDetail = isObjectOrNull(error.detail) && error.detail !== null && !Array.isArray(error.detail) ? error.detail : error.detail === void 0 ? {} : { commandDetail: error.detail };
    const sodaError = {
      sdMessage: error.sdMessage,
      exitCode: error.exitCode,
      detail: { ...existingDetail, enabled: false },
      cause: error
    };
    if (error.hint !== void 0) {
      sodaError.hint = error.hint;
    }
    if (error.code !== void 0) {
      sodaError.code = error.code;
    }
    throw new SodaError(sodaError);
  }
}
function requireName(verb, name) {
  if (!name) {
    throw new SodaError({ sdMessage: `soda: 'sd sidequest ${verb}' needs a sidequest name.` });
  }
}
function parseOwnerFromArgv(argv) {
  const literal = argv.findIndex((arg) => arg === "-o");
  if (literal >= 0 && literal + 1 < argv.length) {
    return argv[literal + 1];
  }
  return void 0;
}
function parseSparsePathsFromArgv(argv) {
  const sparseIndex = argv.findIndex((arg) => arg === "-z");
  if (sparseIndex < 0) {
    return void 0;
  }
  const paths = [];
  for (let i = sparseIndex + 1; i < argv.length; i++) {
    const current = argv[i];
    if (current.startsWith("--")) {
      break;
    }
    paths.push(current);
  }
  return paths.length > 0 ? paths : void 0;
}
function parseMetadataPairsFromArgv(argv) {
  const pairs = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "-m") {
      const next = argv[i + 1];
      if (next !== void 0 && !next.startsWith("-")) {
        pairs.push(next);
        i += 1;
      }
      continue;
    }
  }
  return pairs;
}
function validateSparsePaths(repoRoot, sparsePaths) {
  if (!sparsePaths || sparsePaths.length === 0) {
    return;
  }
  for (const sparsePath of sparsePaths) {
    const resolvedPath = path4.resolve(repoRoot, sparsePath);
    const relativePath = path4.relative(repoRoot, resolvedPath);
    if (relativePath.startsWith("..") || path4.isAbsolute(relativePath)) {
      throw new SodaError({
        sdMessage: `soda: sparse path must be inside the repository: ${sparsePath}`,
        hint: "Use a path relative to the repository root."
      });
    }
    if (!fs.existsSync(resolvedPath)) {
      throw new SodaError({
        sdMessage: `soda: sparse path does not exist in the repository: ${sparsePath}`,
        hint: "Choose an existing path relative to the repository root."
      });
    }
  }
}
function parseConfiguredSparsePaths(raw) {
  const parts = raw.split(",");
  const paths = parts.map((part) => part.trim());
  if (paths.some((part) => part.length === 0)) {
    throw new SodaError({
      sdMessage: "soda: sidequest.sparse contains an empty path segment.",
      hint: "Use a comma-separated list of repository-relative paths, for example: src,docs"
    });
  }
  return paths;
}
function resolveSparsePaths(ctx, sparseOpt) {
  if (sparseOpt !== void 0) {
    return sparseOpt;
  }
  const configured = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir }).resolve("sidequest.sparse")?.value;
  return configured === void 0 ? void 0 : parseConfiguredSparsePaths(configured);
}
function resolveRootWithinWindowsPathBudget(repoRoot, root, name, baseSha, explicitRoot) {
  if (process.platform !== "win32") {
    return root;
  }
  const longestPath = longestTrackedPath(repoRoot, baseSha);
  if (longestPath.length === 0 || fitsWindowsPathBudget(root, name, longestPath)) {
    return root;
  }
  const fallback = path4.join(path4.parse(repoRoot).root, WINDOWS_SHORT_SIDEQUEST_ROOT);
  if (!explicitRoot && fitsWindowsPathBudget(fallback, name, longestPath)) {
    return fallback;
  }
  const attempted = path4.join(root, name, longestPath).length;
  const fallbackLength = path4.join(fallback, name, longestPath).length;
  throw new SodaError({
    sdMessage: `soda: sidequest path would exceed Windows MAX_PATH (${attempted}/${WINDOWS_MAX_PATH}): ${path4.join(root, name)}`,
    hint: explicitRoot ? `Use a shorter -r. The shortest automatic fallback would be ${fallback} (${fallbackLength}/${WINDOWS_MAX_PATH}).` : `Use a shorter sidequest name or configure sidequest.root. The automatic fallback ${fallback} would still be ${fallbackLength}/${WINDOWS_MAX_PATH}.`
  });
}
function fitsWindowsPathBudget(root, name, longestPath) {
  return path4.join(root, name, longestPath).length < WINDOWS_MAX_PATH;
}
function longestTrackedPath(repoRoot, ref) {
  const tree = pal.commit.lsTreeRecursiveZ(ref, repoRoot);
  if (tree.status !== 0) {
    throw new SodaError({ sdMessage: `soda: failed to inspect tracked paths for sidequest path budget: ${tree.stderr.trim()}` });
  }
  let longest = "";
  for (const record of tree.stdout.split("\0")) {
    if (!record) {
      continue;
    }
    const tab = record.indexOf("	");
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
function parseAllFromArgv(argv) {
  return argv.some((arg) => arg === "-a");
}
function belongsToRepo(entry, hereIdentity) {
  return entry.repoIdentity !== void 0 && sameRepoIdentity(
    /* SAFETY: asserted as RepoIdentity. */
    entry.repoIdentity,
    hereIdentity
  );
}
function mainRepoRootOf(repoRoot) {
  return path4.dirname(mainGitDir(repoRoot));
}
async function startSidequest(ctx, name, rootOpt, setupOpt, owner, sparseOpt, fromStreamOpt, metadataPairs) {
  await sweepOrphanedSidequests(ctx.repoRoot, ctx.homeDir);
  if (!isValidPendingClName(name)) {
    throw invalidPendingClName(name);
  }
  if (name === DEFAULT_STREAM) {
    throw new SodaError({ sdMessage: "soda: 'default' is reserved; choose another sidequest name." });
  }
  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === void 0) {
    streams = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === void 0) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  if (!fromStreamOpt && streams.streams[name]) {
    throw new SodaError({
      sdMessage: `soda: a stream named ${name} already exists.`,
      hint: "Choose a different sidequest name."
    });
  }
  if (readGlobalSidequests(ctx.homeDir).sidequests[name]) {
    throw new SodaError({
      sdMessage: `soda: a sidequest named ${name} already exists.`,
      hint: "Sidequest names are global; 'sd sidequest' lists them. Choose another name."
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
  let originRef = currentOriginStream === DEFAULT_STREAM ? head.ref ?? `refs/sd/streams/${currentOriginStream}` : `refs/sd/streams/${currentOriginStream}`;
  let sidequestState = "active";
  let sidequestRef = `refs/sd/streams/${name}`;
  if (fromStreamOpt) {
    const inherited = streams.streams[fromStreamOpt];
    if (!inherited) {
      throw new SodaError({
        sdMessage: `soda: no such stream ${fromStreamOpt}.`,
        hint: "Run 'sd stream' to list streams."
      });
    }
    if (!inherited.remoteBranch || !inherited.pr?.sourceRef) {
      throw new SodaError({
        sdMessage: `soda: stream ${fromStreamOpt} is not PR-backed.`,
        hint: "Publish or adopt the review stream first, then start the sidequest from it."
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
    rootOpt !== void 0
  );
  const sqPath = path4.join(root, name);
  if (fs.existsSync(sqPath)) {
    throw new SodaError({
      sdMessage: `soda: sidequest path already exists: ${sqPath}.`,
      hint: "Remove it or choose another name / -r."
    });
  }
  fs.mkdirSync(root, { recursive: true });
  if (!fromStreamOpt) {
    const mk = pal.refs.updateRef(sidequestRef, baseSha, ctx.repoRoot);
    if (mk.status !== 0) {
      throw new SodaError({ sdMessage: `soda: failed to create sidequest stream ref: ${mk.stderr.trim()}` });
    }
  }
  const sparse = Boolean(sparsePaths && sparsePaths.length > 0);
  const add = sparse ? pal.worktree.addNoCheckout(sqPath, sidequestRef, ctx.repoRoot) : pal.worktree.addDetach(sqPath, sidequestRef, ctx.repoRoot);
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
    const set = pal.worktree.sparseCheckoutSet(sparsePaths, sqPath);
    if (set.status !== 0) {
      pal.worktree.removeForce(sqPath, ctx.repoRoot);
      if (!fromStreamOpt) {
        pal.refs.deleteRef(sidequestRef, ctx.repoRoot, baseSha);
      }
      throw new SodaError({ sdMessage: `soda: failed to set sparse checkout paths for sidequest worktree: ${set.stderr.trim()}` });
    }
  }
  const wtName = worktreeName(sqPath);
  const createdAt = (/* @__PURE__ */ new Date()).toISOString();
  let startMetadata;
  if (metadataPairs && metadataPairs.length > 0) {
    let validated;
    try {
      validated = metadataFromAssignments(metadataPairs);
    } catch (err) {
      throw new SodaError({
        sdMessage: `soda: ${/* SAFETY: asserted as Error. */
        err.message}`,
        hint: "Pass -m key=value (repeatable)."
      });
    }
    if (!validated.ok) {
      throw new SodaError({
        sdMessage: `soda: ${validated.reason}.`,
        hint: "Shrink or drop metadata pairs and retry start."
      });
    }
    startMetadata = metadataFieldForWrite(validated.metadata);
  }
  await mutateStreams(ctx.workspaceDir, (s) => {
    if (!fromStreamOpt && !s.streams[name]) {
      s.streams[name] = { name, createdAt, tip: baseSha };
      recordTipHistory(s.streams[name], "sidequest-start", baseSha, null);
    }
    s.current[wtName] = sidequestStream;
  });
  const entry = {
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
    createdAt
  };
  if (owner !== void 0) {
    entry.owner = owner;
  }
  if (startMetadata !== void 0) {
    entry.metadata = startMetadata;
  }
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
      hint: "Sidequest names are global; 'sd sidequest' lists them. Choose another name."
    });
  }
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
      ...setupRecordFields(setup)
    ],
    `Started sidequest ${name} at ${sqPath}.${setupMessageSuffix(setup)}`
  );
  return rs;
}
function resolveSetupMode(ctx, setupOpt) {
  const raw = setupOpt ?? new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir }).resolve("sidequest.setup")?.value;
  if (raw === "off" || raw === "install") {
    return raw;
  }
  return "auto";
}
function setupRecordFields(setup) {
  const fields = [{ tag: "bootstrapStatus", value: setup.status }];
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
function setupMessageSuffix(setup) {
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
function originAhead(entry) {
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
function safeStreamTip(entry) {
  try {
    return revParse(`refs/sd/streams/${entry.stream}`, entry.repoRoot);
  } catch {
    return null;
  }
}
function deriveLastActivity(entry) {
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
  return new Date(parsed * 1e3).toISOString();
}
function discoverFinishedSidequestRecords(repoRoot) {
  const out = pal.commit.logFormat(["--all", "--format=%H%x09%B"], repoRoot);
  if (out.status !== 0) {
    throw new SodaError({ sdMessage: `soda: could not inspect sidequest history in ${repoRoot}: ${out.stderr.trim()}` });
  }
  const records = [];
  const blocks = splitCommitLogBlocks(out.stdout);
  for (const block of blocks) {
    const sep = block.indexOf("	");
    if (sep < 0) {
      continue;
    }
    const mergeCommit = block.slice(0, sep).trim();
    const message = block.slice(sep + 1);
    const trailers = /* @__PURE__ */ new Map();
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
      reviewCommands: reviewCommandsForCommit(mergeCommit)
    });
  }
  return records;
}
function splitCommitLogBlocks(stdout) {
  const blocks = [];
  let current = [];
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
function historySidequests(ctx) {
  return structured("sidequest", discoverFinishedSidequestRecords(ctx.repoRoot));
}
function inspectSidequest(ctx, target) {
  if (!target) {
    throw new SodaError({ sdMessage: "soda: 'sd sidequest inspect' needs a merge commit or sidequest name." });
  }
  const normalized = target.trim();
  const hit = resolveFinishedSidequestRecord(ctx.repoRoot, normalized);
  if (!hit) {
    throw new SodaError({
      sdMessage: `soda: no finished sidequest found for ${normalized}.`,
      hint: "Run 'sd sidequest history' to list finished sidequests."
    });
  }
  return structured("sidequest", [hit]);
}
function reviewSidequest(ctx, target) {
  if (!target) {
    throw new SodaError({ sdMessage: "soda: 'sd sidequest review' needs a sidequest name or merge commit." });
  }
  const normalized = target.trim();
  const here = mainRepoRootOf(ctx.repoRoot);
  const hereIdentity = repoIdentity(here);
  const entry = Object.values(readGlobalSidequests(ctx.homeDir).sidequests).find(
    (candidate) => belongsToRepo(candidate, hereIdentity) && candidate.name === normalized && (candidate.state === "active" || candidate.state === "published")
  );
  if (entry) {
    return structured("sidequest", [{ status: entry.state, name: entry.name, reviewCommands: reviewCommandsForStream(entry.stream) }]);
  }
  const hit = resolveFinishedSidequestRecord(ctx.repoRoot, normalized);
  if (!hit) {
    throw new SodaError({
      sdMessage: `soda: no sidequest found for ${normalized}.`,
      hint: "Run 'sd sidequest history' to list finished sidequests or 'sd sidequest' to list active ones."
    });
  }
  return structured("sidequest", [{ status: "finished", mergeCommit: hit.mergeCommit, name: hit.name, reviewCommands: hit.reviewCommands }]);
}
function resolveFinishedSidequestRecord(repoRoot, target) {
  const normalized = target.trim();
  const records = discoverFinishedSidequestRecords(repoRoot);
  const resolvedCommit = pal.history.resolveCommit(normalized, repoRoot);
  return records.find((record) => {
    if (resolvedCommit && record.mergeCommit === resolvedCommit) {
      return true;
    }
    return record.name === normalized;
  }) ?? null;
}
function listSidequests(gctx, owner) {
  const registry = readGlobalSidequests(gctx.homeDir);
  const all = Object.values(registry.sidequests);
  const hereIdentity = gctx.mainRepoRoot ? tryRepoIdentity(gctx.mainRepoRoot) : null;
  const scoped = gctx.mainRepoRoot ? hereIdentity ? all.filter((e) => belongsToRepo(e, hereIdentity)) : [] : all;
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
        { tag: "metadata", value: metadataForEmit(readSidequestMetadata(e)) }
      ],
      `${e.name} -> ${e.path}`
    );
  }
  return rs;
}
function asStringList(value) {
  if (value === void 0) {
    return [];
  }
  return Array.isArray(value) ? value : [value];
}
async function updateSidequestMetadataCommand(gctx, name, cmdOpts) {
  const setRaw = asStringList(cmdOpts.set);
  const unsetKeys = asStringList(cmdOpts.unset);
  const ifMatchRaw = asStringList(cmdOpts.ifMatch);
  const clear = Boolean(cmdOpts.clear);
  if (!clear && setRaw.length === 0 && unsetKeys.length === 0) {
    throw new SodaError({
      sdMessage: "soda: 'sd sidequest metadata' needs -p, -u, and/or -x.",
      hint: "Example: sd sidequest metadata <name> -p run.host=claude -i run.host=old"
    });
  }
  let setPairs;
  let ifMatch;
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
      sdMessage: `soda: ${/* SAFETY: asserted as Error. */
      err.message}`,
      hint: "Pass -p key=value / -i key=value."
    });
  }
  let nextMetadata;
  let casFailed = false;
  let failReason;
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
      ifMatch
    });
    if (!result.ok) {
      casFailed = Boolean(result.casFailed);
      failReason = result.reason;
      return;
    }
    nextMetadata = result.metadata;
    const written = metadataFieldForWrite(result.metadata);
    if (written === void 0) {
      delete entry.metadata;
    } else {
      entry.metadata = written;
    }
  });
  if (failReason) {
    const sodaError = {
      sdMessage: `soda: ${failReason}.`,
      hint: casFailed ? "Re-read metadata with 'sd sidequest list' and retry with matching -i values." : "Run 'sd sidequest list' to inspect sidequests."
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
      { tag: "metadata", value: metadataForEmit(nextMetadata) }
    ],
    `Updated metadata for sidequest ${name}.`
  );
  return rs;
}
async function reclaimSidequests(name, gctx, remover = tryRemoveWorktreeDir) {
  const registry = readGlobalSidequests(gctx.homeDir);
  const all = Object.values(registry.sidequests);
  const hereIdentity = gctx.mainRepoRoot ? tryRepoIdentity(gctx.mainRepoRoot) : null;
  const scoped = gctx.mainRepoRoot ? hereIdentity ? all.filter((e) => belongsToRepo(e, hereIdentity)) : [] : all;
  const scopeNames = new Set(scoped.map((entry) => entry.name));
  let targets;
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
    { currentCwd: gctx.cwd }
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
        results: sortedOutcomes.map((outcome) => ({ name: outcome.name, path: outcome.path, status: outcome.status }))
      }
    });
  }
  const rs = new ResultSet("sidequest");
  for (const outcome of sortedOutcomes) {
    rs.addRecord(
      [
        { tag: "status", value: outcome.status },
        { tag: "name", value: outcome.name },
        { tag: "path", value: outcome.path }
      ],
      `${outcome.status === "removed" ? "Removed" : outcome.status === "retained" ? "Retained" : "Skipped"} sidequest ${outcome.name}.`
    );
  }
  return rs;
}
function diagnoseSidequests(gctx, name) {
  const registry = readGlobalSidequests(gctx.homeDir);
  const all = Object.values(registry.sidequests);
  const hereIdentity = gctx.mainRepoRoot ? tryRepoIdentity(gctx.mainRepoRoot) : null;
  const scoped = name ? all.filter((e) => e.name === name) : gctx.mainRepoRoot ? hereIdentity ? all.filter((e) => belongsToRepo(e, hereIdentity)) : [] : all;
  if (name && scoped.length === 0) {
    throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
  }
  return structured("sidequest", scoped.map((entry) => diagnoseOne(entry)));
}
function diagnoseOne(entry) {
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
    recommendation: staleBase ? `Run 'sd sidequest recover ${entry.name} -t <known-good-tip>' before finishing.` : "No semantic sidequest corruption detected."
  };
}
function readTipHistory(entry) {
  try {
    return readStreams(repoWorkspaceDir(entry.repoRoot)).streams[entry.stream]?.tipHistory ?? [];
  } catch {
    return [];
  }
}
async function recoverSidequest(name, to, homeDir) {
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
    path: entry.path
  }]);
}
function lastJournalCommand(entry, command) {
  try {
    const records = readRecords(journalDir(repoWorkspaceDir(entry.repoRoot)));
    const hit = records.find(
      (record) => record.type === "begin" && record.command === command && (record.recovery?.stream === entry.stream || record.recovery?.sidequest === entry.name || record.worktree === entry.wtName)
    );
    return hit && hit.type === "begin" ? { eventId: hit.eventId, ts: hit.ts } : null;
  } catch {
    return null;
  }
}
function pathSidequest(name, homeDir) {
  const entry = readGlobalSidequests(homeDir).sidequests[name];
  if (!entry) {
    throw new SodaError({ sdMessage: `soda: no such sidequest ${name}.`, hint: "Run 'sd sidequest' to list sidequests." });
  }
  const rs = new ResultSet("sidequest");
  rs.addRecord(
    [
      { tag: "name", value: entry.name },
      { tag: "path", value: entry.path },
      { tag: "state", value: entry.state }
    ],
    entry.path
  );
  return rs;
}
function resolveRefreshTarget(ctx, name) {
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
      hint: "Start one with 'sd sidequest start <name>', or name the sidequest to refresh."
    });
  }
  throw new SodaError({
    sdMessage: `soda: ${mine.length} sidequests of this worktree; name the one to refresh.`,
    hint: `Run 'sd sidequest refresh <name>'. 'sd sidequest' lists them.`
  });
}
async function refreshSidequest(ctx, name) {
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
  const currentRef = {
    ref: entry.stream,
    name: `sidequest ${entry.name}`,
    kind: "stream",
    location: "local",
    current: true,
    commit: currentTip
  };
  const otherRef = {
    ref: entry.originRef.replace(/^refs\/heads\//, ""),
    name: entry.originStream === DEFAULT_STREAM ? entry.originRef.replace(/^refs\/heads\//, "") : `stream ${entry.originStream}`,
    kind: entry.originStream === DEFAULT_STREAM ? "branch" : "stream",
    location: "local",
    current: false,
    commit: originTip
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
    force: false
  });
  if (conflicts.length > 0) {
    return structured("sidequest", [
      {
        status: "conflicted",
        name: entry.name,
        stream: entry.stream,
        conflicts: conflicts.map((c) => ({ path: c.path }))
      }
    ]);
  }
  await finalizeMerge(sqCtx, { d: `Refresh sidequest ${entry.name} from ${otherRef.name}` });
  await markRefreshed(entry.name, originTip, ctx.homeDir);
  return structured("sidequest", [{ status: "refreshed", name: entry.name, stream: entry.stream }]);
}
function statusSidequest(ctx, name) {
  const entry = resolveRefreshTarget(ctx, name);
  return structured("sidequest", [inspectSidequestStatus(entry)]);
}
function inspectSidequestStatus(entry) {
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
      pr: null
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
    pr: review.pr
  };
}
function resolvePublishedSidequestReview(entry) {
  const workspaceDir = repoWorkspaceDir(entry.repoRoot);
  const streams = readStreams(workspaceDir);
  const stream = streams.streams[entry.stream];
  if (!stream) {
    throw new SodaError({
      sdMessage: `soda: could not find stream ${entry.stream} for sidequest ${entry.name}.`,
      hint: "Run 'sd sidequest diagnose' to inspect sidequest state."
    });
  }
  const remote = stream.remote ?? "origin";
  const sourceRef = stream.pr?.sourceRef ?? reviewRef(stream.remoteBranch);
  const targetRef = stream.pr?.targetRef ?? reviewRef(streams.defaultBranch ?? "main");
  if (!sourceRef || !targetRef) {
    throw new SodaError({
      sdMessage: `soda: stream ${entry.stream} is missing PR anchors needed to inspect or close sidequest ${entry.name}.`,
      hint: "Run 'sd status' to inspect the binding, then establish or repair binding metadata with 'sd push <branch> -t <target>' before retrying."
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
    pr: stream.pr ? { ...stream.pr } : null
  };
}
function classifyPublishedSidequestDrift(localTip, remoteTip, repoRoot) {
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
async function closeSidequest(ctx, name) {
  const entry = resolveRefreshTarget(ctx, name);
  if (entry.state !== "published") {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} is not PR-backed/published.`,
      hint: "Only sidequests started from a published review stream can be closed."
    });
  }
  await assertSidequestClean(entry, "close");
  const review = resolvePublishedSidequestReview(entry);
  if (!review.localTip) {
    throw new SodaError({ sdMessage: `soda: sidequest stream ${entry.stream} has no commits to close.` });
  }
  return closePublishedSidequest(ctx, entry, review);
}
async function closePublishedSidequest(ctx, entry, review) {
  const leaseTip = review.localTip;
  if (!leaseTip) {
    throw new SodaError({ sdMessage: `soda: sidequest stream ${entry.stream} has no commits to close.` });
  }
  const pruneOpts = {
    leaseTip,
    mergedCommit: null
  };
  if (ctx.wtName === entry.wtName) {
    pruneOpts.worktree = "hollow";
  }
  const pruneOutcome = await pruneSidequest(
    entry,
    pruneOpts,
    ctx.homeDir
  );
  if (pruneOutcome === "leaseFailed") {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} advanced during close.`,
      hint: `Run 'sd sidequest status ${entry.name}' and retry the close once the review state is stable.`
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
      pr: review.pr
    }
  }]);
}
function resolveFinishTarget(ctx, name) {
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
    (e) => belongsToRepo(e, hereIdentity) && e.originWtName === ctx.wtName
  );
  if (mine.length === 1) {
    return mine[0];
  }
  if (mine.length === 0) {
    throw new SodaError({
      sdMessage: "soda: no sidequest of this worktree to finish.",
      hint: "Start one with 'sd sidequest start <name>', or name the sidequest to finish."
    });
  }
  throw new SodaError({
    sdMessage: `soda: ${mine.length} sidequests of this worktree; name the one to finish.`,
    hint: `Run 'sd sidequest finish <name>'. 'sd sidequest' lists them.`
  });
}
async function finishSidequest(ctx, name, dryRun, force, owner, all, description) {
  if (description && !name && (owner || all)) {
    throw new SodaError({
      sdMessage: "soda: description cannot be applied to a batch finish. One authored description cannot describe several independent folds.",
      hint: "Finish each sidequest by name with its own description."
    });
  }
  if (!name && (owner || all)) {
    return finishBatch(ctx, dryRun, force, owner);
  }
  const entry = resolveFinishTarget(ctx, name);
  return finishEntry(ctx, entry, dryRun, force, description);
}
async function finishBatch(ctx, dryRun, force, owner) {
  const hereIdentity = repoIdentity(mainRepoRootOf(ctx.repoRoot));
  const scoped = Object.values(readGlobalSidequests(ctx.homeDir).sidequests).filter((e) => belongsToRepo(e, hereIdentity));
  const selected = owner ? scoped.filter((e) => e.owner === owner) : scoped;
  if (selected.length === 0) {
    throw new SodaError({
      sdMessage: owner ? `soda: no sidequests found for owner ${owner}.` : "soda: no sidequests to finish in this repo.",
      hint: "Run 'sd sidequest' to list sidequests."
    });
  }
  const ordered = [...selected].sort((a, b) => a.name.localeCompare(b.name));
  const records = [];
  for (const sel of ordered) {
    let entry = readGlobalSidequests(ctx.homeDir).sidequests[sel.name];
    if (!entry) {
      continue;
    }
    if (!dryRun && entry.state === "active") {
      const originTip = revParse(entry.originRef, entry.repoRoot);
      if (originTip && originTip !== entry.baseSha) {
        const refreshed = await refreshSidequest(ctx, entry.name);
        const refreshRec = (
          /* SAFETY: asserted as Array<JsonObject>. */
          refreshed.data[0]
        );
        if (refreshRec && refreshRec.status === "conflicted") {
          records.push({ ...refreshRec, status: "needs-refresh" });
          continue;
        }
        entry = readGlobalSidequests(ctx.homeDir).sidequests[sel.name] ?? entry;
      }
    }
    const result = await finishEntry(ctx, entry, dryRun, force);
    for (
      const rec of
      /* SAFETY: asserted as unknown[]. */
      result.data
    ) {
      records.push(rec);
    }
  }
  return structured("sidequest", records);
}
async function finishEntry(ctx, entry, dryRun, force, description) {
  if (entry.state === "orphaned") {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} is orphaned; its work was already finished${entry.mergedCommit ? ` as ${entry.mergedCommit}` : ""}.`,
      hint: "Its directory could not be removed earlier. Run 'sd doctor fix', or start a new sidequest to reclaim it."
    });
  }
  const fromInside = ctx.wtName === entry.wtName;
  const fromOrigin = ctx.wtName === entry.originWtName;
  if (!fromInside && !fromOrigin) {
    throw new SodaError({
      sdMessage: `soda: 'sd sidequest finish ${entry.name}' must run from the origin worktree or from inside the sidequest.`,
      hint: "Finish it from its origin worktree, or from inside the sidequest itself."
    });
  }
  if (entry.state === "published") {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} is PR-backed/published and cannot be finished locally.`,
      hint: `Use 'sd sidequest close ${entry.name}' after review completion, or 'sd sidequest abandon ${entry.name}' if the review is discarded.`
    });
  }
  await assertSidequestClean(entry, "finish");
  const theirs = revParse(`refs/sd/streams/${entry.stream}`, entry.repoRoot);
  if (!theirs) {
    throw new SodaError({ sdMessage: `soda: sidequest stream ${entry.stream} has no commits.` });
  }
  const originTip = revParse(entry.originRef, entry.repoRoot);
  const ours = originTip;
  if (!ours) {
    throw new SodaError({ sdMessage: "soda: the origin worktree has no commits to finish into." });
  }
  const stale = Boolean(originTip && originTip !== entry.baseSha);
  if (dryRun) {
    const streamTip = safeStreamTip(entry);
    const tipCommit = streamTip ?? entry.baseSha;
    const dryRunCheckConfig = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir }).resolve("sidequest.finishCheck")?.value;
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
        vdiffCommand: `sd vdiff -s ${entry.name}`
      },
      next: stale ? [`sd sidequest refresh ${entry.name}`] : [`sd sidequest finish ${entry.name}`]
    }]);
  }
  if (stale) {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} must be refreshed before finish can touch the origin.`,
      hint: `Run 'sd sidequest refresh ${entry.name}', resolve conflicts inside the sidequest, then run 'sd sidequest finish ${entry.name}'.`
    });
  }
  const expectedBase = originTip ? pal.history.mergeBase(theirs, originTip, entry.repoRoot).stdout.trim() || null : null;
  if (expectedBase && expectedBase !== entry.baseSha) {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} metadata is stale; baseSha ${entry.baseSha} no longer matches merge-base ${expectedBase}.`,
      hint: `Run 'sd sidequest diagnose ${entry.name}', then 'sd sidequest recover ${entry.name} -t <known-good-tip>' before finishing.`
    });
  }
  const finishCheckConfig = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir }).resolve("sidequest.finishCheck")?.value;
  const bypassCheck = force && planSidequestCheck(entry.path, finishCheckConfig).configured;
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
            stream: entry.stream
          },
          finishCheck: (() => {
            const check = {
              status: finishCheck.status,
              cwd: entry.path
            };
            if (finishCheck.command !== void 0) {
              check.command = finishCheck.command;
            }
            if (finishCheck.exitCode !== void 0) {
              check.exitCode = finishCheck.exitCode;
            }
            if (finishCheck.timedOut !== void 0) {
              check.timedOut = finishCheck.timedOut;
            }
            if (finishCheck.durationMs !== void 0) {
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
            `sd sidequest finish ${entry.name}`
          ]
        }
      });
    }
  }
  const originTipAfterCheck = revParse(entry.originRef, entry.repoRoot);
  if (originTipAfterCheck && originTipAfterCheck !== entry.baseSha) {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} must be refreshed before finish can touch the origin.`,
      hint: `Run 'sd sidequest refresh ${entry.name}', resolve conflicts inside the sidequest, then run 'sd sidequest finish ${entry.name}'.`
    });
  }
  if (fromInside) {
    if (theirs === ours || isAncestor(theirs, ours, entry.repoRoot)) {
      const outcome2 = await pruneSidequest(entry, { leaseTip: theirs, mergedCommit: ours, worktree: "hollow" }, ctx.homeDir);
      const { cleanup: cleanup2, reason: reason2 } = finishCleanup(outcome2);
      if (outcome2 === "leaseFailed") {
        await markFinishing(entry.name, ctx.homeDir);
      }
      return finishResult(entry.name, ours, null, cleanup2, reason2, bypassCheck);
    }
    assertOriginClean(entry.repoRoot, entry.name);
    return await finishFromInside(ctx, entry, { ours, theirs, bypassCheck, description });
  }
  const base = pal.history.mergeBase(ours, theirs, ctx.repoRoot);
  const baseSha = base.status === 0 ? base.stdout.trim() || null : null;
  const footprint = baseSha ? foldFootprint(ctx.repoRoot, baseSha, ours, theirs) : /* @__PURE__ */ new Set();
  assertOriginClean(ctx.repoRoot, entry.name, footprint);
  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === void 0) {
    streams = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === void 0) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  const originStream = currentStream(streams, ctx.wtName);
  const head = readHeadDirect(ctx.repoRoot);
  const originMoved = originStream !== entry.originStream || originStream === DEFAULT_STREAM && head.ref !== null && head.ref !== entry.originRef;
  if (originMoved) {
    throw new SodaError({
      sdMessage: `soda: the origin worktree has moved off the line sidequest ${entry.name} started on (${entry.originStream}).`,
      hint: `Switch back with 'sd stream ${entry.originStream}' before finishing it.`
    });
  }
  if (theirs === ours || isAncestor(theirs, ours, ctx.repoRoot)) {
    const outcome2 = await pruneSidequest(entry, { leaseTip: theirs, mergedCommit: ours }, ctx.homeDir);
    const { cleanup: cleanup2, reason: reason2 } = finishCleanup(outcome2);
    if (outcome2 === "leaseFailed") {
      await markFinishing(entry.name, ctx.homeDir);
    }
    return finishResult(entry.name, ours, null, cleanup2, reason2, bypassCheck);
  }
  let targetRef;
  let currentRef;
  if (originStream === DEFAULT_STREAM) {
    if (!head.ref) {
      throw new SodaError({
        sdMessage: "soda: the origin worktree is on a detached HEAD, not the default branch.",
        hint: "Finish from the worktree the sidequest was started from."
      });
    }
    targetRef = head.ref;
    const branch = head.ref.replace(/^refs\/heads\//, "");
    currentRef = { ref: branch, name: branch, kind: "branch", location: "local", current: true, commit: ours };
  } else {
    targetRef = `refs/sd/streams/${originStream}`;
    currentRef = { ref: originStream, name: `stream ${originStream}`, kind: "stream", location: "local", current: true, commit: ours };
  }
  const otherRef = {
    ref: entry.stream,
    name: `sidequest ${entry.name}`,
    kind: "stream",
    location: "local",
    current: false,
    commit: theirs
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
    affectedPaths: footprint
  });
  if (conflicts.length > 0) {
    await markFinishing(entry.name, ctx.homeDir);
    return structured("sidequest", [
      {
        status: "conflicted",
        name: entry.name,
        stream: entry.stream,
        conflicts: conflicts.map((c) => ({ path: c.path }))
      }
    ]);
  }
  const finishDescription = buildFinishSidequestDescription(entry, currentRef.name, theirs, bypassCheck, description);
  await finalizeMerge(ctx, { d: finishDescription });
  const mergeCommit = revParse("HEAD", ctx.repoRoot);
  const outcome = await pruneSidequest(entry, { leaseTip: theirs, mergedCommit: mergeCommit }, ctx.homeDir);
  const { cleanup, reason } = finishCleanup(outcome);
  if (outcome === "leaseFailed") {
    await markFinishing(entry.name, ctx.homeDir);
  }
  return finishResult(entry.name, mergeCommit, [ours, theirs], cleanup, reason, bypassCheck);
}
async function markFinishing(name, homeDir) {
  await mutateGlobalSidequests(homeDir, (s) => {
    if (s.sidequests[name]) {
      s.sidequests[name].state = "finishing";
    }
  });
}
async function markRefreshed(name, baseSha, homeDir) {
  await mutateGlobalSidequests(homeDir, (s) => {
    if (s.sidequests[name]) {
      s.sidequests[name].baseSha = baseSha;
      s.sidequests[name].state = "active";
    }
  });
}
function sidequestContext(ctx, entry) {
  return {
    ...ctx,
    repoRoot: entry.path,
    workspaceDir: repoWorkspaceDir(entry.repoRoot),
    wtName: entry.wtName
  };
}
async function abandonSidequest(name, force, homeDir, owner, mainRepoRoot) {
  const registry = readGlobalSidequests(homeDir);
  const all = Object.values(registry.sidequests);
  const hereIdentity = mainRepoRoot ? tryRepoIdentity(mainRepoRoot) : null;
  const scoped = mainRepoRoot ? hereIdentity ? all.filter((entry2) => belongsToRepo(entry2, hereIdentity)) : [] : all;
  const matches = owner && !name ? scoped.filter((entry2) => entry2.owner === owner) : name ? [registry.sidequests[name]] : [];
  if (owner && !name) {
    if (matches.length === 0) {
      throw new SodaError({ sdMessage: `soda: no sidequests found for owner ${owner}.`, hint: "Run 'sd sidequest' to list sidequests." });
    }
    const rs2 = new ResultSet("sidequest");
    const safeMatches = [...matches].sort((a, b) => a.name.localeCompare(b.name));
    for (const entry2 of safeMatches) {
      if (!force) {
        await assertSidequestClean(entry2, "abandon");
      }
      const outcome2 = await pruneSidequest(entry2, { leaseTip: null, mergedCommit: null }, homeDir);
      if (outcome2 === "orphaned") {
        rs2.addRecord(
          [
            { tag: "status", value: "orphaned" },
            { tag: "name", value: entry2.name },
            { tag: "owner", value: entry2.owner ?? null }
          ],
          `Abandoned sidequest ${entry2.name}; its directory could not be removed and will be reclaimed later.`
        );
      } else {
        rs2.addRecord(
          [
            { tag: "status", value: "abandoned" },
            { tag: "name", value: entry2.name },
            { tag: "owner", value: entry2.owner ?? null }
          ],
          `Abandoned sidequest ${entry2.name}.`
        );
      }
    }
    return rs2;
  }
  requireName("abandon", name);
  const currentName = name;
  const entry = currentName ? registry.sidequests[currentName] : void 0;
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
      `Abandoned sidequest ${currentName}; its directory could not be removed and will be reclaimed later.`
    );
  } else {
    rs.addRecord([{ tag: "status", value: "abandoned" }, { tag: "name", value: currentName }], `Abandoned sidequest ${currentName}.`);
  }
  return rs;
}
function sidequestByName(ctx, name, state) {
  const here = mainRepoRootOf(ctx.repoRoot);
  const hereIdentity = repoIdentity(here);
  const hit = readGlobalSidequests(ctx.homeDir).sidequests[name];
  if (!hit || !belongsToRepo(hit, hereIdentity) || hit.state !== state) {
    throw new SodaError({
      sdMessage: "soda: could not find the sidequest for this finish transaction.",
      hint: "Run 'sd sidequest diagnose' to inspect sidequest state."
    });
  }
  return hit;
}
function sidequestNameForTransaction(ctx, txn, state) {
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
      hint: "Run 'sd sidequest diagnose' to inspect sidequest state."
    });
  }
  return hit.name;
}
async function completeSidequestRefreshAfterContinue(ctx, sidequestName, baseSha) {
  const entry = sidequestByName(ctx, sidequestName, "active");
  await markRefreshed(entry.name, baseSha, ctx.homeDir);
}
async function completeSidequestRefreshAfterMerge(ctx, txn) {
  const sidequestName = sidequestNameForTransaction(ctx, txn, "active");
  await completeSidequestRefreshAfterContinue(ctx, sidequestName, txn.incomingCommit);
}
async function reactivateSidequestFinishAfterAbort(ctx, sidequestName) {
  const entry = sidequestByName(ctx, sidequestName, "finishing");
  await mutateGlobalSidequests(ctx.homeDir, (s) => {
    const current = s.sidequests[entry.name];
    if (current) {
      current.state = "active";
    }
  });
}
async function completeSidequestFinishAfterContinue(ctx, sidequestName, leaseTip, mergeCommit) {
  const entry = sidequestByName(ctx, sidequestName, "finishing");
  const outcome = await pruneSidequest(entry, { leaseTip, mergedCommit: mergeCommit }, ctx.homeDir);
  if (outcome === "leaseFailed") {
    await markFinishing(entry.name, ctx.homeDir);
    return { name: entry.name, pruned: false };
  }
  return { name: entry.name, pruned: outcome === "removed" };
}
function repoPresent(entry) {
  return fs.existsSync(path4.join(entry.repoRoot, ".git"));
}
function originRefLabel(entry) {
  if (entry.originStream === DEFAULT_STREAM) {
    return entry.originRef.replace(/^refs\/heads\//, "");
  }
  return `stream ${entry.originStream}`;
}
function collectFilesUnder(repoRoot, rel) {
  const abs = path4.join(repoRoot, rel);
  let stat;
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
  const out = [];
  for (const name of fs.readdirSync(abs)) {
    out.push(...collectFilesUnder(repoRoot, `${rel}/${name}`));
  }
  return out;
}
function dirtyPorcelainPaths(repoRoot, porcelain) {
  const out = [];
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
function pathPrefixes(rel) {
  const normalized = normalizePath(rel);
  if (!normalized || normalized === ".") {
    return [];
  }
  const parts = normalized.split("/").filter(Boolean);
  const prefixes = [];
  let prefix = "";
  for (const part of parts) {
    prefix = prefix ? `${prefix}/${part}` : part;
    prefixes.push(prefix);
  }
  return prefixes;
}
function pathsCollide(a, b) {
  const aPrefixes = new Set(pathPrefixes(a));
  const bPrefixes = new Set(pathPrefixes(b));
  for (const prefix of aPrefixes) {
    if (bPrefixes.has(prefix)) {
      return true;
    }
  }
  return false;
}
function assertOriginClean(originWorktree, name, footprint) {
  const status = pal.index.statusFull(originWorktree);
  if (status.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: could not inspect the origin worktree at ${originWorktree}: ${status.stderr.trim()}`
    });
  }
  if (status.stdout.trim().length > 0 && !allDirtyPathsEqualHead(originWorktree, status.stdout)) {
    const dirtyPaths = dirtyPorcelainPaths(originWorktree, status.stdout).filter((rel) => !pathEqualsHead(originWorktree, rel));
    const collides = footprint ? dirtyPaths.some((rel) => [...footprint].some((candidate) => pathsCollide(rel, candidate))) : dirtyPaths.length > 0;
    if (collides) {
      throw new SodaError({
        sdMessage: `soda: the origin worktree has uncommitted changes; finishing sidequest ${name} would fold over them.`,
        hint: footprint ? "Commit or revert them in the origin worktree, then finish the sidequest." : "Commit or revert them in the origin worktree, then finish the sidequest. Rerun from the origin worktree to preserve unrelated changes."
      });
    }
  }
}
async function finishFromInside(ctx, entry, args) {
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
        conflicts: conflicts.map((c) => ({ path: c.path }))
      }
    ]);
  }
  const resolver = new ConfigResolver({ repoRoot: entry.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
  const descriptionText = buildFinishSidequestDescription(entry, originRefLabel(entry), theirs, bypassCheck, description);
  const ct = pal.commit.commitTree(resolver.gitConfigArgs(), tree, descriptionText, [ours, theirs], { cwd: entry.repoRoot });
  if (ct.status !== 0) {
    throw new SodaError({ sdMessage: `soda: failed to record the finish merge commit: ${ct.stderr.trim()}` });
  }
  const mergeCommit = ct.stdout.trim();
  updateRefCas(entry.originRef, mergeCommit, ours, entry.repoRoot);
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
async function assertSidequestClean(entry, verb) {
  if (!fs.existsSync(entry.path)) {
    return;
  }
  const status = pal.index.statusFull(entry.path);
  if (status.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: could not inspect sidequest ${entry.name} worktree at ${entry.path}: ${status.stderr.trim()}`
    });
  }
  if (status.stdout.trim().length > 0) {
    await healStaleCleanIndexEntries(entry.path, status.stdout);
  }
  const healedStatus = pal.index.statusFull(entry.path);
  if (healedStatus.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: could not inspect sidequest ${entry.name} worktree at ${entry.path}: ${healedStatus.stderr.trim()}`
    });
  }
  if (healedStatus.stdout.trim().length > 0 && !allDirtyPathsEqualHead(entry.path, healedStatus.stdout)) {
    throw new SodaError({
      sdMessage: `soda: sidequest ${entry.name} has uncommitted changes.`,
      hint: verb === "abandon" ? `Finish it, or pass -f to discard the sidequest and its work.` : `Submit or revert them inside the sidequest first.`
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
function allDirtyPathsEqualHead(repoRoot, porcelain) {
  const paths = dirtyPorcelainPaths(repoRoot, porcelain);
  return paths.length > 0 && paths.every((rel) => pathEqualsHead(repoRoot, rel));
}
async function healStaleCleanIndexEntries(repoRoot, porcelain) {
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
function pathEqualsHead(repoRoot, rel) {
  const abs = path4.join(repoRoot, rel);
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
function finishCleanup(outcome) {
  switch (outcome) {
    case "removed":
      return { cleanup: "pruned", reason: null };
    case "orphaned":
      return { cleanup: "orphaned", reason: null };
    case "leaseFailed":
      return { cleanup: "finishing", reason: "stream advanced during finish; sidequest marked finishing, retry sd sidequest finish" };
  }
}
async function pruneSidequest(entry, opts, homeDir) {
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
  fs.rmSync(worktreeDir(workspaceDir, entry.wtName), { recursive: true, force: true });
  await mutateStreams(workspaceDir, (s) => {
    delete s.current[entry.wtName];
    delete s.streams[entry.stream];
  });
  if (worktreeMode === "hollow") {
    hollowWorktreeDir(entry.path);
    await markOrphaned(entry, homeDir, opts.mergedCommit);
    return "orphaned";
  }
  if (tryRemoveWorktreeDir(repoRoot, entry.path)) {
    await mutateGlobalSidequests(homeDir, (s) => {
      delete s.sidequests[entry.name];
    });
    return "removed";
  }
  await markOrphaned(entry, homeDir, opts.mergedCommit);
  return "orphaned";
}
async function markOrphaned(entry, homeDir, mergedCommit) {
  await mutateGlobalSidequests(homeDir, (s) => {
    const e = s.sidequests[entry.name];
    if (e) {
      e.state = "orphaned";
      delete e.metadata;
      if (mergedCommit) {
        e.mergedCommit = mergedCommit;
      }
    }
  });
}
function reviewCommandsForCommit(commit) {
  if (!commit) {
    return ["sd diff -c", "sd vdiff -c", "sd sidequest inspect"];
  }
  return [`sd diff -c ${commit}`, `sd vdiff -c ${commit}`, `sd sidequest inspect ${commit}`];
}
function reviewCommandsForStream(stream) {
  return [`sd diff -s ${stream}`, `sd vdiff -s ${stream}`];
}
function buildFinishSidequestDescription(entry, currentRefName, tip, checkBypassed, description) {
  const trailerLines = [
    `Sidequest-Name: ${entry.name}`,
    `Sidequest-Base: ${entry.baseSha}`,
    `Sidequest-Tip: ${tip}`,
    `Sidequest-Stream: ${entry.stream}`,
    `Sidequest-Origin-Stream: ${entry.originStream}`,
    `Sidequest-Origin-Ref: ${entry.originRef}`
  ];
  if (checkBypassed) {
    trailerLines.push("Sidequest-Finish-Check: bypassed via -f");
  }
  if (description) {
    return [description, "", ...trailerLines].join("\n");
  }
  return [`Finish sidequest ${entry.name} into ${currentRefName}`, "", ...trailerLines].join("\n");
}
function finishResult(name, commit, parents, cleanup, reason, checkBypassed) {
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
        reviewCommands: reviewCommandsForCommit(commit)
      }
    }
  ]);
}

export {
  registerSidequest,
  reclaimSidequests,
  sidequestNameForTransaction,
  completeSidequestRefreshAfterContinue,
  completeSidequestRefreshAfterMerge,
  reactivateSidequestFinishAfterAbort,
  completeSidequestFinishAfterContinue,
  finishCleanup
};
