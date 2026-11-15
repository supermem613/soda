#!/usr/bin/env node
import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  classifyCliDispatch,
  loadCliRoute
} from "./chunk-EZCOHMRZ.js";
import {
  ConfigResolver,
  maybeWriteJournalSentinel
} from "./chunk-IPXSZ7BA.js";
import {
  formatIndexLsFilesS,
  profileDir
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import {
  parseGitConfigIni,
  readPerfToggle
} from "./chunk-3MS64B5W.js";
import {
  createPerfSink,
  findRepoRoot,
  readHeadShaRef,
  realGitRun,
  realGitRunAsync,
  realGitRunStreamAsync,
  realGritsSlotRun,
  realUserGitRun,
  repoWorkspaceDir,
  requireGitBackend,
  resolveGitDir,
  runWithPerf,
  setGitBackend,
  setGitSpawnWarn
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  ExitSignal,
  productionHost
} from "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  formatRawError
} from "./chunk-RV4J47W2.js";
import {
  isRuntimeFunction,
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/cli/runCli.ts
import path2 from "node:path";

// src/grits/configList.ts
import path from "node:path";
function isNullConfigPath(p) {
  if (p === void 0 || p === "") {
    return false;
  }
  const norm = p.replace(/\\/g, "/").toLowerCase();
  return norm === "nul" || norm === "/dev/null" || norm === "null";
}
function addFile(chunks, origin, filePath) {
  if (isNullConfigPath(filePath) || !fs.existsSync(filePath)) {
    return;
  }
  let text;
  try {
    text = fs.readFileSync(filePath, "utf8");
  } catch {
    return;
  }
  for (const [key, value] of parseGitConfigIni(text)) {
    chunks.push(origin);
    chunks.push(`${key}
${value}`);
  }
}
function localConfigPath(repoRoot) {
  try {
    const gitDir = resolveGitDir(repoRoot);
    const commonDirFile = path.join(gitDir, "commondir");
    if (fs.existsSync(commonDirFile)) {
      const commonDir = fs.readFileSync(commonDirFile, "utf8").trim();
      const commonGitDir = path.isAbsolute(commonDir) ? commonDir : path.resolve(gitDir, commonDir);
      return path.join(commonGitDir, "config");
    }
    return path.join(gitDir, "config");
  } catch {
    return null;
  }
}
function encodeList(chunks) {
  const body = chunks.length === 0 ? "" : `${chunks.join("\0")}\0`;
  return { status: 0, stdout: Buffer.from(body, "utf8"), stderr: "" };
}
function gitConfigListFromFiles(repoRoot, localOnly) {
  const chunks = [];
  const local = localConfigPath(repoRoot);
  if (localOnly) {
    if (local) {
      let text = "";
      try {
        text = fs.readFileSync(local, "utf8");
      } catch {
        return encodeList([]);
      }
      for (const [key, value] of parseGitConfigIni(text)) {
        chunks.push(`${key}
${value}`);
      }
    }
    return encodeList(chunks);
  }
  const system = process.env.GIT_CONFIG_SYSTEM;
  if (system) {
    addFile(chunks, `file:${system}`, system);
  }
  const globalOverride = process.env.GIT_CONFIG_GLOBAL;
  if (globalOverride) {
    addFile(chunks, `file:${globalOverride}`, globalOverride);
  } else {
    const home = process.env.HOME || process.env.USERPROFILE;
    if (home) {
      addFile(chunks, `file:${path.join(home, ".gitconfig")}`, path.join(home, ".gitconfig"));
      addFile(
        chunks,
        `file:${path.join(home, ".config", "git", "config")}`,
        path.join(home, ".config", "git", "config")
      );
    }
  }
  if (local) {
    addFile(chunks, `file:${local}`, local);
  }
  return encodeList(chunks);
}

// src/grits/dispatch.ts
function stripConfigOverrides(args) {
  const out = [];
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === "-c") {
      i += 1;
      continue;
    }
    out.push(args[i]);
  }
  return out;
}
function hasFlag(args, flag) {
  return args.includes(flag);
}
function afterDoubleDash(args) {
  const idx = args.indexOf("--");
  if (idx === -1) {
    return [];
  }
  return args.slice(idx + 1);
}
function firstPositional(args) {
  for (const token of args.slice(1)) {
    if (token === "--") {
      break;
    }
    if (!token.startsWith("-")) {
      return token;
    }
  }
  return void 0;
}
function positionals(args) {
  const out = [];
  for (let i = 1; i < args.length; i += 1) {
    const token = args[i];
    if (token === "--") {
      break;
    }
    if (token.startsWith("-")) {
      continue;
    }
    out.push(token);
  }
  return out;
}
function repoContext(cwd, extra = {}) {
  return { repositoryPath: cwd, ...extra };
}
function dispatchStatus(args, cwd) {
  const pathspecs = afterDoubleDash(args).map((spec) => spec.replace(/^:\(literal\)/, ""));
  if (hasFlag(args, "--porcelain=v2") && hasFlag(args, "--branch")) {
    return { kind: "pal", slot: "statusBranch", context: repoContext(cwd) };
  }
  if (hasFlag(args, "--porcelain=v1") || hasFlag(args, "--porcelain")) {
    if (hasFlag(args, "--ignored")) {
      return { kind: "pal", slot: "statusFullWithIgnored", context: repoContext(cwd) };
    }
    if (pathspecs.length === 1) {
      return { kind: "pal", slot: "statusFullScoped", context: repoContext(cwd, { path: pathspecs[0] }) };
    }
    if (pathspecs.length > 1) {
      return null;
    }
    if (hasFlag(args, "-z") || hasFlag(args, "--porcelain=v1")) {
      return { kind: "pal", slot: "statusFull", context: repoContext(cwd) };
    }
    return { kind: "pal", slot: "statusPorcelain", context: repoContext(cwd) };
  }
  return null;
}
function dispatchLsFiles(args) {
  const rest = args.slice(1);
  if (rest.length === 1 && (rest[0] === "-s" || rest[0] === "--stage")) {
    return { kind: "ls-files-s" };
  }
  return null;
}
function dispatchConfig(args, cwd) {
  if (hasFlag(args, "--list")) {
    return { kind: "config-list", localOnly: hasFlag(args, "--local") };
  }
  if (hasFlag(args, "--get") || hasFlag(args, "--show-origin")) {
    const key = firstPositional(args);
    if (!key) {
      return null;
    }
    return { kind: "pal", slot: "configShowOrigin", context: repoContext(cwd, { path: key }) };
  }
  return null;
}
function dispatchUpdateIndex(args, cwd, stdin) {
  if (hasFlag(args, "--index-info")) {
    return { kind: "pal", slot: "updateIndexInfo", context: repoContext(cwd, { stdin }) };
  }
  if (hasFlag(args, "--force-remove")) {
    const pathspec = firstPositional(args);
    return {
      kind: "pal",
      slot: hasFlag(args, "--") ? "updateIndexForceRemovePathspec" : "updateIndexForceRemove",
      context: repoContext(cwd, { path: pathspec })
    };
  }
  if (hasFlag(args, "--cacheinfo")) {
    return {
      kind: "pal",
      slot: "updateIndexCacheinfo",
      context: repoContext(cwd, { stdin: firstPositional(args) })
    };
  }
  return null;
}
function dispatchRevList(args, cwd) {
  if (hasFlag(args, "--parents")) {
    return {
      kind: "pal",
      slot: "revListParents",
      context: repoContext(cwd, { rev: firstPositional(args) ?? "HEAD" })
    };
  }
  if (hasFlag(args, "--objects")) {
    return {
      kind: "pal",
      slot: "revListObjects",
      context: repoContext(cwd, { rev: firstPositional(args) ?? "HEAD" })
    };
  }
  if (hasFlag(args, "--count")) {
    const range = firstPositional(args);
    if (!range || range.includes("..")) {
      return null;
    }
    return { kind: "pal", slot: "revListCount", context: repoContext(cwd, { rev: range }) };
  }
  if (hasFlag(args, "--max-parents=0")) {
    return { kind: "pal", slot: "firstCommit", context: repoContext(cwd, { rev: "HEAD" }) };
  }
  return null;
}
function dispatchHashObject(args, cwd, stdin) {
  const write = hasFlag(args, "-w");
  const stdinFlag = hasFlag(args, "--stdin");
  const stdinPaths = hasFlag(args, "--stdin-paths");
  const pathFlag = args.find((token) => token.startsWith("--path="));
  if (stdinPaths) {
    const paths = (stdin ?? "").split(/\r?\n/).filter((line) => line.length > 0);
    return {
      kind: "pal",
      slot: write ? "hashObjectWriteBatch" : "hashObjectWriteBatchAsync",
      context: repoContext(cwd, { paths, stdin })
    };
  }
  if (stdinFlag) {
    const extra = pathFlag ? { path: pathFlag.slice("--path=".length), stdin } : { stdin };
    return {
      kind: "pal",
      slot: write ? "hashObjectStdin" : "hashObjectNoWrite",
      context: repoContext(cwd, extra)
    };
  }
  const filePath = firstPositional(args);
  if (!filePath) {
    return null;
  }
  return {
    kind: "pal",
    slot: write ? "hashObjectForPath" : "hashObjectForPathNoWrite",
    context: repoContext(cwd, { path: filePath })
  };
}
function dispatchGitArgs(args, cwd, stdin) {
  const stripped = stripConfigOverrides(args);
  if (stripped.length === 0) {
    return null;
  }
  const verb = stripped[0];
  switch (verb) {
    case "status":
      return dispatchStatus(stripped, cwd);
    case "config":
      return dispatchConfig(stripped, cwd);
    case "ls-files":
      return dispatchLsFiles(stripped);
    case "hash-object":
      return dispatchHashObject(stripped, cwd, stdin);
    case "rev-parse":
      return { kind: "pal", slot: "revParse", context: repoContext(cwd, { rev: firstPositional(stripped) ?? "HEAD" }) };
    case "rev-list":
      return dispatchRevList(stripped, cwd);
    case "read-tree":
      return { kind: "pal", slot: "readTree", context: repoContext(cwd, { rev: firstPositional(stripped) ?? "HEAD" }) };
    case "write-tree":
      return { kind: "pal", slot: "writeTree", context: repoContext(cwd) };
    case "update-index":
      return dispatchUpdateIndex(stripped, cwd, stdin);
    case "update-ref": {
      if (hasFlag(stripped, "-d")) {
        return { kind: "pal", slot: "deleteRef", context: repoContext(cwd, { ref: firstPositional(stripped) }) };
      }
      const refs = positionals(stripped);
      const slot = hasFlag(stripped, "--no-deref") ? "updateRefNoDeref" : "updateRef";
      return { kind: "pal", slot, context: repoContext(cwd, { ref: refs[0], newId: refs[1] }) };
    }
    case "branch":
      if (hasFlag(stripped, "-r") && hasFlag(stripped, "--contains")) {
        return {
          kind: "pal",
          slot: "remoteBranchesContaining",
          context: repoContext(cwd, { rev: firstPositional(stripped) })
        };
      }
      return null;
    case "checkout": {
      if (hasFlag(stripped, "--detach")) {
        return { kind: "pal", slot: "checkoutDetach", context: repoContext(cwd, { target: firstPositional(stripped) }) };
      }
      const dash = afterDoubleDash(stripped);
      if (dash.length > 0) {
        return {
          kind: "pal",
          slot: "checkoutPath",
          context: repoContext(cwd, { rev: firstPositional(stripped), path: dash[0] })
        };
      }
      return { kind: "pal", slot: "checkout", context: repoContext(cwd, { target: firstPositional(stripped) }) };
    }
    case "reset":
      if (hasFlag(stripped, "--hard")) {
        return { kind: "pal", slot: "resetHard", context: repoContext(cwd, { target: firstPositional(stripped) ?? "HEAD" }) };
      }
      return null;
    case "merge":
      if (hasFlag(stripped, "--ff-only")) {
        return { kind: "pal", slot: "mergeFfOnly", context: repoContext(cwd, { target: firstPositional(stripped) }) };
      }
      return null;
    case "rebase":
      if (hasFlag(stripped, "--abort")) {
        return { kind: "pal", slot: "rebaseAbort", context: repoContext(cwd) };
      }
      if (hasFlag(stripped, "--onto")) {
        const pos = positionals(stripped);
        return {
          kind: "pal",
          slot: "rebaseOnto",
          context: repoContext(cwd, { target: pos[0], rev: pos[1], ref: pos[2] })
        };
      }
      return null;
    case "tag": {
      if (hasFlag(stripped, "-d")) {
        return { kind: "pal", slot: "tagDelete", context: repoContext(cwd, { name: firstPositional(stripped) }) };
      }
      if (hasFlag(stripped, "--list")) {
        return { kind: "pal", slot: "tagList", context: repoContext(cwd, { name: firstPositional(stripped) }) };
      }
      if (hasFlag(stripped, "-a")) {
        const messageIdx = stripped.indexOf("-m");
        return {
          kind: "pal",
          slot: "tagAnnotated",
          context: repoContext(cwd, {
            name: firstPositional(stripped),
            message: messageIdx >= 0 ? stripped[messageIdx + 1] : void 0
          })
        };
      }
      return { kind: "pal", slot: "tagCreate", context: repoContext(cwd, { name: firstPositional(stripped) }) };
    }
    case "ls-tree": {
      const rev = firstPositional(stripped) ?? "HEAD";
      if (hasFlag(stripped, "--name-only") && hasFlag(stripped, "-z")) {
        return { kind: "pal", slot: "lsTreeNameOnlyZ", context: repoContext(cwd, { rev }) };
      }
      if (hasFlag(stripped, "--name-only")) {
        return { kind: "pal", slot: "lsTreeNameOnly", context: repoContext(cwd, { rev }) };
      }
      if (hasFlag(stripped, "-r") && hasFlag(stripped, "-z")) {
        return { kind: "pal", slot: "lsTreeRecursiveZ", context: repoContext(cwd, { rev }) };
      }
      if (hasFlag(stripped, "-z")) {
        return {
          kind: "pal",
          slot: "lsTreeInfoZ",
          context: repoContext(cwd, { rev, path: afterDoubleDash(stripped)[0] })
        };
      }
      return {
        kind: "pal",
        slot: "lsTreePath",
        context: repoContext(cwd, { rev, path: afterDoubleDash(stripped)[0] })
      };
    }
    case "mktree":
      return { kind: "pal", slot: "mktree", context: repoContext(cwd, { stdin }) };
    case "show":
      return { kind: "pal", slot: "show", context: repoContext(cwd, { rev: firstPositional(stripped) ?? "HEAD" }) };
    case "log":
      return { kind: "pal", slot: "logFormat", context: repoContext(cwd, { rev: firstPositional(stripped) ?? "HEAD" }) };
    case "diff": {
      if (hasFlag(stripped, "--no-index")) {
        const files = afterDoubleDash(stripped);
        return { kind: "pal", slot: "noIndex", context: repoContext(cwd, { path: files[0], dest: files[1] }) };
      }
      if (hasFlag(stripped, "--cached") && hasFlag(stripped, "--quiet")) {
        return {
          kind: "pal",
          slot: "cachedQuiet",
          context: repoContext(cwd, { path: afterDoubleDash(stripped)[0] })
        };
      }
      if (hasFlag(stripped, "--cached") && hasFlag(stripped, "--name-only")) {
        return { kind: "pal", slot: "stagedNames", context: repoContext(cwd) };
      }
      if (hasFlag(stripped, "--name-only") && hasFlag(stripped, "--diff-filter=U")) {
        return { kind: "pal", slot: "unmergedNames", context: repoContext(cwd) };
      }
      if (hasFlag(stripped, "--name-status")) {
        const revs = positionals(stripped);
        if (revs.length >= 2) {
          return {
            kind: "pal",
            slot: "nameStatusZBetween",
            context: repoContext(cwd, { rev: revs[0], otherRev: revs[1] })
          };
        }
        return { kind: "pal", slot: "nameStatusZ", context: repoContext(cwd, { rev: revs[0] }) };
      }
      return null;
    }
    case "cat-file":
      if (hasFlag(stripped, "-t")) {
        return { kind: "pal", slot: "catFileType", context: repoContext(cwd, { rev: firstPositional(stripped) }) };
      }
      return { kind: "pal", slot: "catBlob", context: repoContext(cwd, { rev: firstPositional(stripped) }) };
    case "commit-tree": {
      const pos = positionals(stripped);
      const messageIdx = stripped.indexOf("-m");
      const parents = [];
      for (let i = 0; i < stripped.length; i += 1) {
        if (stripped[i] === "-p" && stripped[i + 1]) {
          parents.push(stripped[i + 1]);
        }
      }
      return {
        kind: "pal",
        slot: "commitTree",
        context: repoContext(cwd, {
          tree: pos[0],
          message: messageIdx >= 0 ? stripped[messageIdx + 1] : void 0,
          parents
        })
      };
    }
    case "blame":
      return {
        kind: "pal",
        slot: hasFlag(stripped, "--contents") ? "porcelain" : "revPath",
        context: repoContext(cwd, { path: afterDoubleDash(stripped)[0] ?? firstPositional(stripped) })
      };
    case "merge-base":
      return {
        kind: "pal",
        slot: "mergeBase",
        context: repoContext(cwd, { rev: positionals(stripped)[0], otherRev: positionals(stripped)[1] })
      };
    case "sparse-checkout":
      if (hasFlag(stripped, "init")) {
        return { kind: "pal", slot: "sparseCheckoutInitCone", context: repoContext(cwd) };
      }
      return { kind: "pal", slot: "sparseCheckoutSet", context: repoContext(cwd, { paths: afterDoubleDash(stripped) }) };
    case "worktree": {
      const action = stripped[1];
      if (action === "remove") {
        return { kind: "pal", slot: "removeForce", context: repoContext(cwd, { path: firstPositional(stripped.slice(1)) }) };
      }
      if (action === "move") {
        const pos = positionals(stripped);
        return { kind: "pal", slot: "move", context: repoContext(cwd, { path: pos[0], dest: pos[1] }) };
      }
      if (action === "prune") {
        return { kind: "pal", slot: "prune", context: repoContext(cwd) };
      }
      if (action === "add" && hasFlag(stripped, "--detach")) {
        const pos = positionals(stripped);
        return { kind: "pal", slot: "addDetach", context: repoContext(cwd, { dest: pos[0], rev: pos[1] }) };
      }
      if (action === "add") {
        const pos = positionals(stripped);
        return { kind: "pal", slot: "addNoCheckout", context: repoContext(cwd, { dest: pos[0], rev: pos[1] }) };
      }
      return null;
    }
    default:
      return null;
  }
}

// src/grits/lsFiles.ts
function gitLsFilesSFromIndex(repoRoot) {
  const text = formatIndexLsFilesS(repoRoot);
  if (text === null) {
    return null;
  }
  return { status: 0, stdout: Buffer.from(text, "utf8"), stderr: "" };
}

// src/grits/backend.ts
function stdinText(opts) {
  if (opts.stdin === void 0) {
    return void 0;
  }
  if (isRuntimeString(opts.stdin)) {
    return opts.stdin;
  }
  return opts.stdin.toString("utf8");
}
function palResult(stdout) {
  return { status: 0, stdout: Buffer.from(stdout, "utf8"), stderr: "" };
}
var GritsGitBackend = class {
  constructor(inner, git, warn, gritsModuleUrl) {
    this.inner = inner;
    this.git = git;
    this.warn = warn;
    this.gritsModuleUrl = gritsModuleUrl;
  }
  inner;
  git;
  warn;
  gritsModuleUrl;
  readHead(repoRoot) {
    return this.inner.readHead(repoRoot);
  }
  hasRepo(repoRoot) {
    return this.inner.hasRepo?.(repoRoot) === true;
  }
  run(args, opts) {
    const mapped = dispatchGitArgs(args, opts.cwd, stdinText(opts));
    if (mapped === null) {
      this.warn(`soda: grits: no PAL slot for git ${args.join(" ")}
`);
      return this.inner.run(args, opts);
    }
    if (mapped.kind === "config-list") {
      return gitConfigListFromFiles(opts.cwd, mapped.localOnly);
    }
    if (mapped.kind === "ls-files-s") {
      return this.serveLsFilesS(args, opts);
    }
    const served = this.runPalSync(mapped.slot, mapped.context, args, opts);
    return served ?? this.inner.run(args, opts);
  }
  async runAsync(args, opts) {
    const mapped = dispatchGitArgs(args, opts.cwd, stdinText(opts));
    if (mapped === null) {
      this.warn(`soda: grits: no PAL slot for git ${args.join(" ")}
`);
      return this.inner.runAsync ? this.inner.runAsync(args, opts) : this.inner.run(args, opts);
    }
    if (mapped.kind === "config-list") {
      return gitConfigListFromFiles(opts.cwd, mapped.localOnly);
    }
    if (mapped.kind === "ls-files-s") {
      return this.serveLsFilesS(args, opts);
    }
    const served = await this.runPal(mapped.slot, mapped.context, args);
    if (served) {
      return served;
    }
    return this.inner.runAsync ? this.inner.runAsync(args, opts) : this.inner.run(args, opts);
  }
  async runStreamAsync(args, opts, onChunk) {
    const mapped = dispatchGitArgs(args, opts.cwd, stdinText(opts));
    if (mapped === null) {
      this.warn(`soda: grits: no PAL slot for git ${args.join(" ")}
`);
      if (this.inner.runStreamAsync) {
        return this.inner.runStreamAsync(args, opts, onChunk);
      }
      const buffered2 = this.inner.run(args, opts);
      if (buffered2.stdout.length > 0) {
        onChunk(buffered2.stdout);
      }
      return { status: buffered2.status, stderr: buffered2.stderr };
    }
    if (mapped.kind === "config-list") {
      const listed = gitConfigListFromFiles(opts.cwd, mapped.localOnly);
      if (listed.stdout.length > 0) {
        onChunk(listed.stdout);
      }
      return { status: listed.status, stderr: listed.stderr };
    }
    if (mapped.kind === "ls-files-s") {
      const listed = this.serveLsFilesS(args, opts);
      if (listed.stdout.length > 0) {
        onChunk(listed.stdout);
      }
      return { status: listed.status, stderr: listed.stderr };
    }
    const served = await this.runPal(mapped.slot, mapped.context, args);
    if (served) {
      if (served.stdout.length > 0) {
        onChunk(served.stdout);
      }
      return { status: served.status, stderr: served.stderr };
    }
    if (this.inner.runStreamAsync) {
      return this.inner.runStreamAsync(args, opts, onChunk);
    }
    const buffered = this.inner.run(args, opts);
    if (buffered.stdout.length > 0) {
      onChunk(buffered.stdout);
    }
    return { status: buffered.status, stderr: buffered.stderr };
  }
  runUserGit(args, opts) {
    return this.inner.runUserGit ? this.inner.runUserGit(args, opts) : this.inner.run(args, opts);
  }
  serveLsFilesS(args, opts) {
    const listed = gitLsFilesSFromIndex(opts.cwd);
    if (listed) {
      return listed;
    }
    this.warn("soda: grits: ls-files -s: index unreadable\n");
    return this.inner.run(args, opts);
  }
  async runPal(slot, context, args) {
    const fn = this.git[slot];
    if (!isRuntimeFunction(fn)) {
      this.warn(`soda: grits: no PAL slot for git ${args.join(" ")}
`);
      return null;
    }
    try {
      const slotFn = fn;
      return palResult(await slotFn(context));
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      this.warn(`soda: grits: ${slot}: ${message}
`);
      return null;
    }
  }
  runPalSync(slot, context, args, opts) {
    if (!this.gritsModuleUrl) {
      this.warn(`soda: grits: no PAL slot for git ${args.join(" ")}
`);
      return null;
    }
    try {
      return realGritsSlotRun(this.gritsModuleUrl, slot, context, opts);
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      this.warn(`soda: grits: ${slot}: ${message}
`);
      return null;
    }
  }
};
function installGritsGitBackend(git, warn, gritsModuleUrl) {
  const inner = requireGitBackend();
  if (inner instanceof GritsGitBackend) {
    return () => void 0;
  }
  setGitBackend(new GritsGitBackend(inner, git, warn, gritsModuleUrl));
  return () => {
    setGitBackend(inner);
  };
}

// src/grits/loader.ts
var GRITS_PACKAGE_SPECIFIER = "@supermem613/grits";
function isMissingGritsPackage(cause) {
  return cause instanceof Error && "code" in cause && cause.code === "ERR_MODULE_NOT_FOUND" && (cause.message.includes(`Cannot find package '${GRITS_PACKAGE_SPECIFIER}'`) || cause.message.includes(`Cannot find package "${GRITS_PACKAGE_SPECIFIER}"`));
}
async function loadConfiguredGrits(opts) {
  const enabled = new ConfigResolver({ homeDir: opts.homeDir }).resolve("grits.enabled")?.value === "true";
  if (!enabled) {
    return null;
  }
  try {
    const importModule = opts.importModule ?? ((specifier) => (
      /* SAFETY: @supermem613/grits owns this published module contract. */
      import(specifier)
    ));
    const loaded = await importModule(GRITS_PACKAGE_SPECIFIER);
    let resolvedUrl;
    try {
      resolvedUrl = import.meta.resolve(GRITS_PACKAGE_SPECIFIER);
    } catch {
      resolvedUrl = loaded.resolvedUrl;
    }
    return { git: loaded.git, resolvedUrl: loaded.resolvedUrl ?? resolvedUrl };
  } catch (cause) {
    if (!isMissingGritsPackage(cause)) {
      throw cause;
    }
    throw new SodaError({
      sdMessage: `soda: grits is enabled but ${GRITS_PACKAGE_SPECIFIER} could not be loaded.`,
      hint: `Install ${GRITS_PACKAGE_SPECIFIER} or set grits.enabled false in the profile config.`,
      cause
    });
  }
}

// src/cli/runCli.ts
function deriveCommandName(argv) {
  for (const token of argv) {
    if (token === "--") {
      break;
    }
    if (!token.startsWith("-")) {
      return token;
    }
  }
  return null;
}
function tryFindRepoRoot(start) {
  try {
    return findRepoRoot(start);
  } catch {
    return void 0;
  }
}
function resolvePerfEnabled(globals, repoRoot) {
  if (globals.perfEnabled === true) {
    return true;
  }
  return repoRoot ? readPerfToggle(repoRoot) : false;
}
function resolvePerfReportPath(globals, command, repoRoot, homeDir) {
  const baseDir = repoRoot ? path2.join(repoWorkspaceDir(repoRoot), "perf") : path2.join(profileDir(homeDir), "perf");
  const stamp = (/* @__PURE__ */ new Date()).toISOString().replace(/[:.]/g, "-");
  const cmd = command ?? "sd";
  const eventId = globals.journalEventId ?? "noevent";
  return path2.join(baseDir, `${stamp}-${cmd}-${eventId}.json`);
}
async function runCli(argv, host, overrides = {}) {
  try {
    const dispatch = classifyCliDispatch(argv);
    const globals = { ...dispatch.globals, ...overrides, host };
    const command = deriveCommandName(argv);
    let uninstallGrits;
    if (command !== "config") {
      const gritsModule = await loadConfiguredGrits({ homeDir: host.homeDir() });
      if (gritsModule !== null) {
        globals.gritsModule = gritsModule;
        const gritsGit = gritsModule.git;
        uninstallGrits = installGritsGitBackend(
          gritsGit,
          (line) => host.err(line),
          gritsModule.resolvedUrl
        );
        setGitSpawnWarn((line) => host.err(line));
      }
    }
    try {
      const workingDir = globals.workingDir ?? process.cwd();
      const repoRoot = tryFindRepoRoot(workingDir);
      let recorder;
      if (resolvePerfEnabled(globals, repoRoot)) {
        recorder = createPerfSink({ enabled: true });
        if (recorder) {
          globals.perf = recorder;
        }
      }
      const runDispatch = async () => {
        if (dispatch.kind === "route") {
          const { runCliRoute } = await loadCliRoute(dispatch.route);
          await runCliRoute(globals, dispatch.remaining);
        } else {
          const { runMainCli } = await import("./cli-main-LL2YXGMX.js");
          await runMainCli(globals, dispatch.remaining);
        }
      };
      const runExecution = () => {
        if (recorder) {
          return runWithPerf(recorder, runDispatch);
        }
        return runDispatch();
      };
      if (recorder) {
        try {
          await runExecution();
        } finally {
          try {
            const reportPath = resolvePerfReportPath(globals, command, repoRoot, host.homeDir());
            const written = recorder.writeReport(reportPath);
            if (written) {
              host.err(`perf report: ${written}
`);
            }
          } catch {
          }
        }
      } else {
        await runExecution();
      }
      maybeWriteJournalSentinel(command, globals, host);
      return host.exitCode();
    } finally {
      uninstallGrits?.();
      setGitSpawnWarn(null);
    }
  } catch (err) {
    if (err instanceof ExitSignal) {
      return err.code;
    }
    if (err instanceof SodaError) {
      const command = deriveCommandName(argv) ?? "sd";
      host.out(formatRawError(command, err.sdMessage, err.hint ?? "Run 'sd help' for usage.", { schema: `sd schema ${command}` }));
      return err.exitCode;
    }
    throw err;
  }
}

// src/platform/realGitBackend.ts
var RealGitBackend = class {
  run(args, opts) {
    return realGitRun(args, opts);
  }
  runAsync(args, opts) {
    return realGitRunAsync(args, opts);
  }
  runStreamAsync(args, opts, onChunk) {
    return realGitRunStreamAsync(args, opts, onChunk);
  }
  runUserGit(args, opts) {
    return realUserGitRun(args, opts);
  }
  readHead(repoRoot) {
    return readHeadShaRef(repoRoot);
  }
};
function installRealGitBackend() {
  const backend = new RealGitBackend();
  setGitBackend(backend);
  return backend;
}

// src/cli.ts
installRealGitBackend();
var code = await runCli(process.argv.slice(2), productionHost);
process.exitCode = code;
