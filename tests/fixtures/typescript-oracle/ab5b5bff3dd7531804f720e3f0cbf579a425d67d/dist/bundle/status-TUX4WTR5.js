import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  resolveStreamIdentity
} from "./chunk-YBQ57KZ5.js";
import {
  listShelves
} from "./chunk-SKXBSMAV.js";
import {
  resolveBindingRemoteTip
} from "./chunk-DFFV43ST.js";
import {
  readConflicts
} from "./chunk-M3UCV6DB.js";
import {
  DEFAULT_CL,
  DEFAULT_STREAM,
  caseCollidingEntries,
  dirtyCollisionVariant,
  fileVisibleForChangelist,
  normalizePath,
  originUrl,
  orphanedSidequestEntryByPath,
  pal,
  phantomEditPathsFromStatus,
  readPending,
  readPendingStaleOpenedDiagnostics,
  readStreams,
  repositoryFromRemoteUrl,
  revListCount,
  sidequestEntryForWorktree
} from "./chunk-EV4QPXXP.js";
import "./chunk-3MS64B5W.js";
import {
  ensureDisabledGitHooksEmpty,
  findRepoRoot,
  getActivePerf,
  isWorkspaceInitialized,
  mainGitDir,
  readHeadDirect,
  repoWorkspaceDir,
  worktreeName
} from "./chunk-5OFI3CXK.js";
import "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  LazyJsonArray,
  StructuredResult,
  createStreamingStringFieldHasher,
  formatErrorJson,
  structuredFragments
} from "./chunk-RV4J47W2.js";
import {
  isObjectOrNull,
  isRuntimeFunction,
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-HXGHUAAV.js";

// src/commands/status.ts
import crypto from "node:crypto";
import path from "node:path";
function extractCommandOpts(args) {
  const maybeCommand = (
    /* SAFETY: asserted as { opts?: () => JsonObject; parent?: { opts?: () => JsonObject } } | undefined. */
    args[1]
  );
  if (maybeCommand && isRuntimeFunction(maybeCommand.opts)) {
    const merged = {};
    let current = maybeCommand;
    while (current) {
      if (isRuntimeFunction(current.opts)) {
        const currentOpts = current.opts();
        Object.assign(merged, currentOpts);
      }
      current = /* SAFETY: asserted as typeof maybeCommand | undefined. */
      current.parent;
    }
    return merged;
  }
  const first = args[0];
  if (first && isObjectOrNull(first) && !Array.isArray(first)) {
    return first;
  }
  return {};
}
function registerStatus(globals) {
  return async (...args) => {
    const opts = (
      /* SAFETY: asserted as AssertionContract. */
      extractCommandOpts(args)
    );
    const summary = opts.summary === true;
    const io = globals.host ?? productionHost;
    ensureDisabledGitHooksEmpty();
    try {
      const rs = await buildStatus(globals, { summary });
      await statusPerfSpanAsync("status:write-output", async () => {
        for (const fragment of structuredFragments(rs)) {
          io.out(fragment);
          const saturated = io.outBackpressure?.();
          if (saturated) {
            await saturated;
          }
        }
      });
    } catch (err) {
      if (err instanceof Error && "sdMessage" in err) {
        io.out(formatErrorJson(
          "status",
          /* SAFETY: asserted as Parameters<typeof formatErrorJson>[1]. */
          err
        ));
        io.setExitCode(1);
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      io.err(`soda: internal error: ${msg}
`);
      io.setExitCode(2);
    }
  };
}
function statusPerfSpan(name, fn, payload) {
  const perf = getActivePerf();
  if (!perf) {
    return fn();
  }
  perf.startSpan(name, payload);
  try {
    return fn();
  } finally {
    perf.endSpan(name);
  }
}
async function statusPerfSpanAsync(name, fn, payload) {
  const perf = getActivePerf();
  if (!perf) {
    return fn();
  }
  perf.startSpan(name, payload);
  try {
    return await fn();
  } finally {
    perf.endSpan(name);
  }
}
function statusMainRepo(mainRepoRoot) {
  const remoteUrl = originUrl(mainRepoRoot);
  const repository = repositoryFromRemoteUrl(remoteUrl);
  return {
    root: mainRepoRoot,
    name: repository ? repository.split("/").at(-1) : path.basename(mainRepoRoot),
    repository,
    remoteUrl
  };
}
function statusMainRepoRoot(repoRoot) {
  try {
    return path.dirname(mainGitDir(repoRoot));
  } catch {
    return repoRoot;
  }
}
var projectFileRecord = (file) => ({
  cl: file.cl,
  action: file.action,
  path: file.path,
  type: file.type,
  auto: file.auto
});
async function buildStatus(globals, options) {
  const summary = options?.summary === true;
  const cwd = globals.workingDir ?? process.cwd();
  const homeDir = globals.host?.homeDir();
  let repoRoot;
  try {
    repoRoot = findRepoRoot(cwd);
  } catch (notInRepoErr) {
    const dangling = orphanedSidequestEntryByPath(cwd, homeDir);
    if (dangling) {
      const huskRoot = dangling.path ? path.resolve(dangling.path) : path.resolve(cwd);
      const huskWtName = dangling.wtName ?? dangling.name ?? path.basename(huskRoot);
      return buildOrphanedSidequestStatus(huskRoot, huskWtName, dangling, { summary });
    }
    throw notInRepoErr;
  }
  const wtName = worktreeName(repoRoot);
  if (!isWorkspaceInitialized(repoRoot)) {
    return buildGitOnlyStatus(repoRoot, wtName, homeDir, { summary });
  }
  const orphaned = sidequestEntryForWorktree(repoRoot, wtName, homeDir);
  if (orphaned?.state === "orphaned") {
    return buildOrphanedSidequestStatus(repoRoot, wtName, orphaned, { summary });
  }
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const url = originUrl(repoRoot);
  const mainRepo = statusMainRepo(statusMainRepoRoot(repoRoot));
  const head = readHeadDirect(repoRoot);
  const streamsState = readStreams(workspaceDir, { wtName });
  const streamIdentity = resolveStreamIdentity(repoRoot, workspaceDir, wtName, { ensureDefaultStream: true });
  const stream = streamIdentity.currentStreamName;
  const identity = resolveStatusStreamIdentity(streamsState, stream, head, streamIdentity.diagnostics);
  const binding = (
    /* SAFETY: asserted as StreamBindingState | undefined. */
    streamsState.streams[stream]
  );
  const pending = statusPerfSpan("status:read-pending", () => readPending(workspaceDir, wtName));
  const diagnostics = statusPerfSpan("status:stale-diagnostics", () => readPendingStaleOpenedDiagnostics(pending, repoRoot));
  const gitState = await readStatusGitState(repoRoot, pending, { summary });
  const files = summary ? void 0 : statusPerfSpan(
    "status:current-files",
    () => currentStatusFiles(repoRoot, pending, gitState.changedPaths, gitState.discovered)
  );
  const caseCollisions = gitState.caseCollisions.map((c) => {
    const dirtyPath = dirtyCollisionVariant(repoRoot, c);
    return {
      path: c.lowerKey,
      dir: c.dir,
      variants: c.variants.map((v) => v.path),
      dirtyPath,
      hint: `sd revert ${dirtyPath} -f`
    };
  });
  const carried = readConflicts(workspaceDir, wtName).conflicts;
  const conflicts = carried.length;
  let opened;
  let defaultOpened;
  let changelists;
  let addedCount;
  let changedCount;
  let deletedCount;
  if (summary) {
    const sc = gitState.summaryCounts;
    let pendingTotal = 0;
    let pendingDefault = 0;
    const pendingNamed = /* @__PURE__ */ new Set();
    let pendingAdded = 0;
    let pendingChanged = 0;
    let pendingDeleted = 0;
    for (const [cl, ch] of Object.entries(pending.changelists)) {
      for (const file of ch.files) {
        if (!fileVisibleForChangelist(pending, repoRoot, cl, file)) {
          continue;
        }
        const key = statusFileKey(repoRoot, file.workspacePath);
        if (cl === DEFAULT_CL && file.auto && !sc.pendingSeen.has(key)) {
          continue;
        }
        pendingTotal += 1;
        if (cl === DEFAULT_CL) {
          pendingDefault += 1;
        } else {
          pendingNamed.add(cl);
        }
        if (file.action === "add") {
          pendingAdded += 1;
        } else if (file.action === "delete") {
          pendingDeleted += 1;
        } else {
          pendingChanged += 1;
        }
      }
    }
    opened = pendingTotal + sc.total;
    defaultOpened = pendingDefault + sc.total;
    changelists = pendingNamed.size + (defaultOpened > 0 ? 1 : 0);
    addedCount = pendingAdded + sc.added;
    changedCount = pendingChanged + sc.changed;
    deletedCount = pendingDeleted + sc.deleted;
  } else {
    defaultOpened = files.filter((file) => file.cl === DEFAULT_CL).length;
    const namedChangelists = new Set(files.filter((file) => file.cl !== DEFAULT_CL).map((file) => file.cl));
    changelists = namedChangelists.size + (defaultOpened > 0 ? 1 : 0);
    const actions = countActions(files);
    opened = files.length;
    addedCount = actions.added;
    changedCount = actions.changed;
    deletedCount = actions.deleted;
  }
  const shelves = listShelves(workspaceDir).length;
  const clean = opened === 0 && conflicts === 0 && caseCollisions.length === 0;
  const blockedSubmit = Object.entries(pending.changelists).filter(([, ch]) => readStatusBlockMetadata(ch).blockedOperations.some((operation) => operation.toLowerCase() === "submit")).map(([cl]) => cl).sort((left, right) => left.localeCompare(right));
  const upstream = gitState.upstream;
  const prView = binding?.pr ? {
    sourceRef: binding.pr.sourceRef ?? "",
    targetRef: binding.pr.targetRef ?? "",
    targetSource: binding.pr.targetSource ?? "",
    lastSeenRemoteTip: binding.pr.lastSeenRemoteTip ?? ""
  } : void 0;
  const sodaStateToken = statusPerfSpan("status:soda-state-token", () => hashJson({
    counts: {
      opened,
      defaultOpened,
      changelists,
      added: addedCount,
      changed: changedCount,
      deleted: deletedCount,
      staleOpened: diagnostics.length,
      conflicts,
      shelves
    },
    conflicts: carried.map((conflict) => [conflict.path, conflict.cls]),
    caseCollisions: caseCollisions.map((c) => [c.path, c.dirtyPath]),
    stream,
    remote: binding?.remote ?? "",
    remoteBranch: binding?.remoteBranch ?? "",
    prSourceRef: binding?.pr?.sourceRef ?? "",
    prTargetRef: binding?.pr?.targetRef ?? "",
    prTargetSource: binding?.pr?.targetSource ?? "",
    prLastSeenRemoteTip: binding?.pr?.lastSeenRemoteTip ?? "",
    blockedSubmit
  }));
  const snapshotToken = hashJson({
    head: head.sha ?? "",
    sodaState: sodaStateToken
  });
  const remoteTip = resolveBindingRemoteTip(repoRoot, binding);
  const headShaForCounts = head.sha ?? "";
  const ahead = remoteTip && headShaForCounts ? revListCount(remoteTip, headShaForCounts, repoRoot) : gitState.ahead;
  const behind = remoteTip && headShaForCounts ? revListCount(headShaForCounts, remoteTip, repoRoot) : gitState.behind;
  const summaryView = {
    repoRoot,
    worktree: wtName,
    initialized: true,
    branch: identity.branch,
    stream,
    // Prompt consumers need the expected branch for a stream to decide whether
    // showing `branch` alongside `stream` adds information or just noise.
    // streamsState is already in memory here, so this costs no extra read.
    defaultBranch: streamsState.defaultBranch ?? "main",
    identity: identity.identity,
    streamIdentity: identity.identity,
    attachedRef: identity.attachedRef,
    remote: binding?.remote ?? "",
    remoteBranch: binding?.remoteBranch ?? "",
    head: head.sha ?? "",
    upstream,
    remoteUrl: url,
    repository: repositoryFromRemoteUrl(url),
    mainRepo,
    ahead,
    behind,
    clean,
    changelists,
    defaultOpened,
    staleOpened: diagnostics.length,
    opened,
    added: addedCount,
    changed: changedCount,
    deleted: deletedCount,
    conflicts,
    shelves,
    snapshotToken,
    sodaStateToken
  };
  if (prView) {
    Object.assign(summaryView, { pr: prView });
  }
  if (blockedSubmit.length > 0) {
    Object.assign(summaryView, { blockedSubmit });
  }
  const fileRecords = summary ? void 0 : new LazyJsonArray(files, projectFileRecord, true);
  const output = summary ? { summary: summaryView } : {
    summary: summaryView,
    files: fileRecords,
    conflicts: buildStatusConflicts(carried, files),
    caseCollisions,
    diagnostics
  };
  return new StructuredResult("status", output);
}
async function buildGitOnlyStatus(repoRoot, wtName, homeDir, options) {
  const head = readHeadDirect(repoRoot);
  const url = originUrl(repoRoot);
  const mainRepo = statusMainRepo(statusMainRepoRoot(repoRoot));
  const gitState = await readStatusGitState(
    repoRoot,
    /* SAFETY: asserted as PendingState. */
    { changelists: {} }
  );
  const files = [...gitState.discovered].sort((left, right) => left.path.localeCompare(right.path));
  const attachedRef = head.ref ? head.ref.replace(/^refs\/heads\//, "") : null;
  const actions = countActions(files);
  const clean = files.length === 0;
  const defaultOpened = files.length;
  const sodaStateToken = hashJson({
    counts: {
      opened: files.length,
      defaultOpened,
      changelists: defaultOpened > 0 ? 1 : 0,
      added: actions.added,
      changed: actions.changed,
      deleted: actions.deleted,
      staleOpened: 0,
      conflicts: 0,
      shelves: 0
    },
    conflicts: [],
    caseCollisions: [],
    stream: DEFAULT_STREAM,
    remoteBranch: "",
    prSourceRef: "",
    prTargetRef: "",
    prLastSeenRemoteTip: "",
    blockedSubmit: []
  });
  const snapshotToken = hashJson({
    head: head.sha ?? "",
    sodaState: sodaStateToken
  });
  const summaryView = {
    repoRoot,
    worktree: wtName,
    initialized: false,
    branch: attachedRef,
    stream: DEFAULT_STREAM,
    // A plain git repo has no soda stream registry, so the branch is the whole
    // identity. Emit the field anyway to keep one summary shape for consumers.
    defaultBranch: "main",
    identity: DEFAULT_STREAM,
    streamIdentity: DEFAULT_STREAM,
    attachedRef,
    remote: "",
    remoteBranch: "",
    head: head.sha ?? "",
    upstream: gitState.upstream,
    remoteUrl: url,
    repository: repositoryFromRemoteUrl(url),
    mainRepo,
    ahead: gitState.ahead,
    behind: gitState.behind,
    clean,
    changelists: defaultOpened > 0 ? 1 : 0,
    defaultOpened,
    staleOpened: 0,
    opened: files.length,
    added: actions.added,
    changed: actions.changed,
    deleted: actions.deleted,
    conflicts: 0,
    shelves: 0,
    snapshotToken,
    sodaStateToken
  };
  attachOrphanedSidequestSummary(summaryView, repoRoot, wtName, homeDir);
  const fileRecords = files.map((file) => ({
    cl: file.cl,
    action: file.action,
    path: file.path,
    type: file.type,
    auto: file.auto
  }));
  const output = options?.summary === true ? { summary: summaryView } : {
    summary: summaryView,
    files: fileRecords,
    conflicts: [],
    diagnostics: []
  };
  return new StructuredResult("status", output);
}
function orphanHuskHeadSha(repoRoot) {
  if (!fs.existsSync(path.join(repoRoot, ".git"))) {
    return "";
  }
  return readHeadDirect(repoRoot).sha ?? "";
}
function buildOrphanedSidequestStatus(repoRoot, wtName, entry, options) {
  const headSha = orphanHuskHeadSha(repoRoot);
  const mergeCommit = entry.mergedCommit ?? entry.mergeCommit;
  const finished = Boolean(mergeCommit);
  const mainRepo = statusMainRepo(entry.repoRoot ? path.resolve(entry.repoRoot) : repoRoot);
  const reclaimHint = finished ? `This sidequest was finished and folded as ${mergeCommit}; its worktree is now an orphaned husk. Leave the sidequest directory before running 'sd sidequest reclaim'. Reclaim it with 'sd sidequest reclaim' or start a new sidequest. For broader repo-scoped stray audits, run 'sd doctor fix'.` : "This sidequest was abandoned; its worktree is now an orphaned husk. Leave the sidequest directory before running 'sd sidequest reclaim'. Reclaim it with 'sd sidequest reclaim' or start a new sidequest. For broader repo-scoped stray audits, run 'sd doctor fix'.";
  const summaryView = {
    repoRoot,
    worktree: wtName,
    initialized: true,
    terminal: true,
    clean: true,
    head: headSha,
    sidequestState: "orphaned",
    sidequestOutcome: finished ? "finished" : "abandoned",
    sidequestName: entry.name ?? "",
    sidequestStream: entry.stream ?? "",
    sidequestOriginStream: entry.originStream ?? "",
    mainRepo,
    reclaimHint
  };
  if (entry.baseSha) {
    summaryView.sidequestBase = entry.baseSha;
  }
  if (entry.owner) {
    summaryView.sidequestOwner = entry.owner;
  }
  if (mergeCommit) {
    summaryView.mergeCommit = mergeCommit;
    summaryView.mergedCommit = mergeCommit;
  }
  const output = options?.summary === true ? { summary: summaryView } : {
    summary: summaryView,
    files: [],
    conflicts: [],
    diagnostics: []
  };
  return new StructuredResult("status", output);
}
function readStatusBlockMetadata(ch) {
  const blocks = Array.isArray(ch.blocks) ? ch.blocks : [];
  const submitBlocks = blocks.filter((block) => block?.op === "submit");
  const reason = submitBlocks.map((block) => block.reason).find((value) => isRuntimeString(value) && value.length > 0);
  const metadata = {
    blockedOperations: submitBlocks.length > 0 ? ["submit"] : []
  };
  if (reason !== void 0) {
    metadata.reason = reason;
  }
  return metadata;
}
function attachOrphanedSidequestSummary(summaryView, repoRoot, wtName, homeDir) {
  const sidequest = sidequestEntryForWorktree(repoRoot, wtName, homeDir);
  if (sidequest?.state !== "orphaned") {
    return;
  }
  const mergeCommit = sidequest.mergedCommit ?? sidequest.mergeCommit;
  Object.assign(summaryView, {
    sidequestState: "orphaned",
    sidequestName: sidequest.name ?? "",
    reclaimHint: "Leave the sidequest directory before running 'sd sidequest reclaim'. Reclaim this orphaned sidequest with 'sd sidequest reclaim' or start a new sidequest. For broader repo-scoped stray audits, run 'sd doctor fix'."
  });
  if (mergeCommit) {
    summaryView.mergeCommit = mergeCommit;
    summaryView.mergedCommit = mergeCommit;
  }
}
function resolveStatusStreamIdentity(streamsState, stream, head, diagnostics) {
  const binding = (
    /* SAFETY: asserted as StreamBindingState | undefined. */
    streamsState.streams[stream]
  );
  const attachedRef = binding?.attachedRef ?? binding?.branch ?? (stream === DEFAULT_STREAM && head.ref ? head.ref.replace(/^refs\/heads\//, "") : null);
  const normalizedRef = attachedRef ? attachedRef.replace(/^refs\/heads\//, "") : null;
  return {
    stream,
    identity: stream,
    attachedRef: normalizedRef,
    branch: normalizedRef,
    diagnostics
  };
}
function currentStatusFiles(repoRoot, pending, changedPaths, discovered) {
  const files = [];
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const file of ch.files) {
      if (!fileVisibleForChangelist(pending, repoRoot, cl, file)) {
        continue;
      }
      const key = statusFileKey(repoRoot, file.workspacePath);
      if (changedPaths && cl === DEFAULT_CL && file.auto && !changedPaths.has(key)) {
        continue;
      }
      files.push({
        cl,
        action: file.action,
        path: path.relative(repoRoot, file.workspacePath).split(path.sep).join("/"),
        type: file.type,
        auto: file.auto === true
      });
    }
  }
  for (const entry of discovered) {
    files.push(entry);
  }
  return files.sort(
    (left, right) => left.cl.localeCompare(right.cl) || left.path.localeCompare(right.path)
  );
}
function discoveredEntryKey(rel, isWin32) {
  const canonical = rel.normalize("NFC");
  return isWin32 ? canonical.toLowerCase() : canonical;
}
function statusFileKey(repoRoot, workspacePath) {
  return normalizePath(path.relative(repoRoot, workspacePath));
}
async function readStatusGitState(repoRoot, pending, options) {
  const summary = options?.summary === true;
  const alreadyOpened = statusPerfSpan("status:already-opened-index", () => new Set(
    Object.values(pending.changelists).flatMap((ch) => ch.files).map((file) => statusFileKey(repoRoot, file.workspacePath))
  ));
  let upstream = "";
  let ahead = 0;
  let behind = 0;
  const changedPaths = /* @__PURE__ */ new Set();
  const discovered = /* @__PURE__ */ new Map();
  const discoveredEditMetadata = /* @__PURE__ */ new Map();
  const isWin32 = process.platform === "win32";
  let summaryAdded = 0;
  let summaryDeleted = 0;
  const summaryEditKeys = /* @__PURE__ */ new Map();
  const summaryEditMetadata = /* @__PURE__ */ new Map();
  const summaryPendingSeen = /* @__PURE__ */ new Set();
  const tokenHasher = createStreamingStringFieldHasher("stdout");
  const handleEntry = (entry) => {
    if (!entry) {
      return;
    }
    if (entry.startsWith("# ")) {
      const [key2, ...rest] = entry.slice(2).split(" ");
      const value = rest.join(" ");
      if (key2 === "branch.upstream") {
        upstream = value;
      } else if (key2 === "branch.ab") {
        const [aheadStr, behindStr] = value.split(/\s+/);
        ahead = parseSignedCount(aheadStr);
        behind = parseSignedCount(behindStr);
      }
      return;
    }
    const parsed = parseStatusV2Entry(entry);
    if (!parsed) {
      return;
    }
    const rel = parsed.path.split("\\").join("/");
    if (rel === ".sd" || rel.startsWith(".sd/")) {
      return;
    }
    const metadata = { ...parsed, path: rel };
    const key = discoveredEntryKey(rel, isWin32);
    const action = classifyStatusAction(parsed.xy);
    if (summary) {
      if (alreadyOpened.has(key)) {
        summaryPendingSeen.add(key);
        return;
      }
      if (action === "add") {
        summaryAdded += 1;
      } else if (action === "delete") {
        summaryDeleted += 1;
      } else {
        summaryEditKeys.set(key, rel);
        summaryEditMetadata.set(key, metadata);
      }
      return;
    }
    changedPaths.add(key);
    if (alreadyOpened.has(key)) {
      return;
    }
    const next = {
      cl: DEFAULT_CL,
      action: classifyStatusAction(parsed.xy),
      path: rel,
      type: "unknown",
      auto: true
    };
    const prev = discovered.get(key);
    discovered.set(key, prev ? mergeStatusActions(repoRoot, rel, prev, next) : next);
    if (action === "edit") {
      discoveredEditMetadata.set(key, metadata);
    }
  };
  let carry = "";
  const streamResult = await statusPerfSpanAsync(
    "status:parse-git-entries",
    () => pal.index.statusBranchStream(repoRoot, (text) => {
      tokenHasher.push(text);
      let start = 0;
      for (; ; ) {
        const boundary = text.indexOf("\0", start);
        if (boundary === -1) {
          break;
        }
        handleEntry(carry + text.slice(start, boundary));
        carry = "";
        start = boundary + 1;
      }
      carry += text.slice(start);
    })
  );
  if (streamResult.status !== 0) {
    const unavailable = {
      upstream: "",
      ahead: 0,
      behind: 0,
      changedPaths: null,
      discovered: [],
      caseCollisions: [],
      token: "git-status-unavailable"
    };
    if (summary) {
      unavailable.summaryCounts = { added: 0, changed: 0, deleted: 0, total: 0, pendingSeen: summaryPendingSeen };
    }
    return unavailable;
  }
  handleEntry(carry);
  const editEntries = summary ? [] : [...discovered.entries()].filter(([, f]) => f.action === "edit");
  if (summary) {
    if (summaryEditKeys.size > 0) {
      const phantoms = phantomEditPathsFromStatus(repoRoot, [...summaryEditMetadata.values()]);
      for (const [key, rel] of [...summaryEditKeys]) {
        if (phantoms.has(rel)) {
          summaryEditKeys.delete(key);
          summaryEditMetadata.delete(key);
        }
      }
    }
  } else if (editEntries.length > 0) {
    const phantoms = phantomEditPathsFromStatus(repoRoot, editEntries.map(([key, f]) => discoveredEditMetadata.get(key) ?? {
      path: f.path,
      xy: ".M"
    }));
    for (const [key, f] of editEntries) {
      if (phantoms.has(f.path)) {
        discovered.delete(key);
        discoveredEditMetadata.delete(key);
      }
    }
  }
  const caseCollisions = statusPerfSpan("status:case-collisions", () => caseCollidingEntries(repoRoot));
  for (const c of caseCollisions) {
    for (const v of c.variants) {
      const vk = normalizePath(v.path);
      if (summary) {
        summaryEditKeys.delete(vk);
      } else {
        discovered.delete(vk);
      }
    }
  }
  const token = statusPerfSpan("status:git-state-token", () => tokenHasher.digest());
  if (summary) {
    const changed = summaryEditKeys.size;
    return {
      upstream,
      ahead,
      behind,
      changedPaths: null,
      discovered: [],
      caseCollisions,
      token,
      summaryCounts: {
        added: summaryAdded,
        changed,
        deleted: summaryDeleted,
        total: summaryAdded + changed + summaryDeleted,
        pendingSeen: summaryPendingSeen
      }
    };
  }
  return {
    upstream,
    ahead,
    behind,
    changedPaths,
    discovered: [...discovered.values()],
    caseCollisions,
    token
  };
}
function mergeStatusActions(repoRoot, rel, prev, next) {
  if (prev.action === next.action) {
    return prev;
  }
  return {
    ...prev,
    action: fs.existsSync(path.join(repoRoot, rel)) ? "edit" : "delete"
  };
}
function parseStatusV2Entry(entry) {
  if (entry.startsWith("? ")) {
    return { xy: "??", path: entry.slice(2) };
  }
  if (entry.startsWith("1 ")) {
    const parts = entry.split(" ");
    if (parts.length < 9) {
      return null;
    }
    return {
      xy: parts[1] ?? "",
      mH: parts[3],
      mI: parts[4],
      mW: parts[5],
      hH: parts[6],
      hI: parts[7],
      path: parts.slice(8).join(" ")
    };
  }
  return null;
}
function parseSignedCount(value) {
  if (!value) {
    return 0;
  }
  return parseInt(value.replace(/^[+-]/, ""), 10) || 0;
}
function classifyStatusAction(xy) {
  const x = xy[0];
  const y = xy[1];
  if (x === "?" && y === "?") {
    return "add";
  }
  if (x === "D" || y === "D") {
    return "delete";
  }
  if (x === "A") {
    return "add";
  }
  return "edit";
}
function countActions(files) {
  let added = 0;
  let changed = 0;
  let deleted = 0;
  for (const file of files) {
    if (file.action === "add") {
      added += 1;
    } else if (file.action === "delete") {
      deleted += 1;
    } else {
      changed += 1;
    }
  }
  return { added, changed, deleted };
}
function buildStatusConflicts(conflicts, files) {
  return conflicts.map((conflict) => {
    const owners = liveConflictOwners(files, conflict.path);
    return { path: conflict.path, cls: owners.length > 0 ? owners : conflict.cls };
  });
}
function liveConflictOwners(files, conflictPath) {
  return files.filter((file) => file.path === conflictPath).map((file) => file.cl);
}
function hashJson(value) {
  return crypto.createHash("sha256").update(JSON.stringify(value)).digest("hex");
}
export {
  discoveredEntryKey,
  registerStatus
};
