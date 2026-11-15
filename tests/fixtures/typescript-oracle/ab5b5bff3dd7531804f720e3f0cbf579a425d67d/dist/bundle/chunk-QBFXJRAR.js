import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  healPhantomDirtyPaths
} from "./chunk-XRVT4HUR.js";
import {
  applyFileMode,
  hasConflictMarkers,
  healCarriedConflicts,
  lookupChunkInCache,
  lookupInCache,
  readResolutionCache
} from "./chunk-OJDWYB2N.js";
import {
  chunkProjection,
  chunksOf,
  markerBlob3
} from "./chunk-XDN6JO7E.js";
import {
  finalizeMerge
} from "./chunk-AYY57MDC.js";
import {
  awaitBarrier,
  mergeTransactionExists,
  readMergeTransaction,
  writeMergeTransactionDirect
} from "./chunk-XKYPAPXZ.js";
import {
  readConflicts,
  writeConflictsDirect
} from "./chunk-M3UCV6DB.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  ConfigResolver,
  autoDiscoverPending,
  carryJournalExists,
  deleteCarryJournal,
  depotToRepoRel,
  hasConfiguredOrigin,
  pruneEmptyDirs,
  readCarryJournal,
  withCarryGuard,
  writeCarryJournal
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_STREAM,
  ReconcileError,
  activeSidequestFor,
  buildTree,
  countCommits,
  currentStream,
  fetchUpstream,
  fetchUpstreamAsync,
  inspectReconcilePlan,
  isAncestor,
  mergeCommits,
  mergeTips,
  mutateState,
  mutateStreams,
  pal,
  pushFailedMessage,
  pushFfAsync,
  readHeadBlob,
  readHeadWorktreeForm,
  readPending,
  readStreams,
  reconcileBranch,
  remoteCommandBlockedInSidequest,
  revListCount,
  revParse,
  reviewRef,
  updateRefCas,
  updateStreamPrBinding,
  withLock,
  writeWorktreeFiltered
} from "./chunk-EV4QPXXP.js";
import {
  ensureRepoLayout,
  readHeadDirect,
  resolveRepoHooksPath,
  runProcessCommand,
  scratchIndexPath
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  isObjectOrNull,
  isRuntimeNumber,
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/git/lifecycleHooks.ts
import path from "node:path";
function lifecycleHooksEnabled(opts) {
  const entry = new ConfigResolver(opts).resolve("lifecycleHooks.enabled");
  return (entry?.value ?? "true").trim().toLowerCase() !== "false";
}
var cachedHookShell;
var lifecycleHookProcessObserverForTests;
function resolveHookShell(cwd) {
  if (cachedHookShell !== void 0) {
    return cachedHookShell;
  }
  if (process.platform !== "win32") {
    cachedHookShell = null;
    return cachedHookShell;
  }
  const execPath = runProcessCommand("git", ["--exec-path"], cwd);
  const reported = isRuntimeString(execPath.stdout) ? execPath.stdout.trim() : "";
  if (reported) {
    let dir = reported.replace(/\//g, path.sep);
    for (let depth = 0; depth < 4; depth += 1) {
      dir = path.dirname(dir);
      for (const relative of [["bin", "sh.exe"], ["usr", "bin", "sh.exe"]]) {
        const candidate = path.join(dir, ...relative);
        if (fs.existsSync(candidate)) {
          cachedHookShell = candidate;
          return cachedHookShell;
        }
      }
    }
  }
  cachedHookShell = null;
  return cachedHookShell;
}
function runHookProcess(hookPath, argv, cwd) {
  const shell = resolveHookShell(cwd);
  if (shell) {
    return runProcessCommand(shell, [hookPath.replace(/\\/g, "/"), ...argv], cwd);
  }
  return runProcessCommand(hookPath, argv, cwd);
}
function runLifecycleHook(cwd, hookName, argv = [], opts) {
  if (opts.noHooks) {
    return {
      hook: hookName,
      ran: false,
      exitCode: 0,
      durationMs: 0,
      outputPreview: "",
      skipped: "flag"
    };
  }
  if (!opts.configEnabled) {
    return {
      hook: hookName,
      ran: false,
      exitCode: 0,
      durationMs: 0,
      outputPreview: "",
      skipped: "config"
    };
  }
  if (opts.preview) {
    return {
      hook: hookName,
      ran: false,
      exitCode: 0,
      durationMs: 0,
      outputPreview: "",
      skipped: "preview"
    };
  }
  const hooksDir = resolveRepoHooksPath(cwd);
  const hookPath = path.join(hooksDir, hookName);
  if (!fs.existsSync(hookPath) || !fs.statSync(hookPath).isFile()) {
    return {
      hook: hookName,
      ran: false,
      exitCode: 0,
      durationMs: 0,
      outputPreview: "",
      skipped: "missing"
    };
  }
  const started = performance.now();
  lifecycleHookProcessObserverForTests?.();
  const result = runHookProcess(hookPath, argv.length > 0 ? argv : [], cwd);
  const stdout = isRuntimeString(result.stdout) ? result.stdout : "";
  const stderr = isRuntimeString(result.stderr) ? result.stderr : "";
  const outputPreview = [stdout, stderr].filter((part) => part.trim() !== "").join("\n").trim();
  const exitCode = isRuntimeNumber(result.status) ? result.status : result.error ? 1 : 0;
  return {
    hook: hookName,
    ran: true,
    exitCode,
    durationMs: Math.max(0, Math.round(performance.now() - started)),
    outputPreview
  };
}

// src/commands/reconcileShared.ts
import path2 from "node:path";
import crypto from "node:crypto";

// src/workspace/conflictBarrier.ts
var CONFLICT_BARRIER = "conflict-barrier";
async function awaitConflictBarrier(workspaceDir) {
  return awaitBarrier(workspaceDir, CONFLICT_BARRIER);
}

// src/merge/chunkRerere.ts
function preResolveChunks(repoRoot, cache, sides, labels) {
  const { chunks, markerSize } = chunksOf(repoRoot, sides);
  const conflictChunks = chunks.filter((c) => c.kind === "conflict");
  if (conflictChunks.length === 0) {
    return { kind: "none" };
  }
  const hasAbsentSide = conflictChunks.some((c) => !c.base.present || !c.ours.present || !c.theirs.present);
  if (hasAbsentSide) {
    return { kind: "none" };
  }
  const decisions = {};
  for (const c of conflictChunks) {
    const hit = lookupChunkInCache(cache, c.id);
    if (hit) {
      decisions[c.id] = { kind: "take-ref", ref: hit.ref };
    }
  }
  const hitCount = Object.keys(decisions).length;
  if (hitCount === 0) {
    return { kind: "none" };
  }
  const decisionMap = new Map(Object.entries(decisions));
  if (hitCount === conflictChunks.length) {
    const projection = chunkProjection(chunks, decisionMap, markerSize, labels);
    if (projection !== null && projection.kind === "content") {
      return { kind: "full", bytes: projection.bytes };
    }
    return { kind: "none" };
  }
  return { kind: "partial", decisions, markerBytes: markerBlob3(chunks, decisionMap, markerSize, labels) };
}

// src/commands/reconcileShared.ts
async function fastForwardHealingPhantoms(theirs, repoRoot) {
  healPhantomDirtyPaths(repoRoot);
  const ff = await pal.merge.mergeFfOnly(theirs, repoRoot);
  if (ff.status === 0) {
    return ff;
  }
  const healed = healPhantomDirtyPaths(repoRoot);
  if (healed.length === 0) {
    return ff;
  }
  return pal.merge.mergeFfOnly(theirs, repoRoot);
}
function shouldIncludeLifecycleHookEnvelope(cwd = process.cwd(), hookName = "post-merge") {
  const target = cwd ?? process.cwd();
  if (!target || !fs.existsSync(target)) {
    return false;
  }
  const hooksDir = resolveRepoHooksPath(target);
  return fs.existsSync(path2.join(hooksDir, hookName));
}
function recordHookEntry(ctx, opts) {
  if (!opts.hookEntries || opts.preview || opts.noHooks || !shouldIncludeLifecycleHookEnvelope(ctx.repoRoot)) {
    return;
  }
  opts.hookEntries.push(runLifecycleHook(ctx.repoRoot, "post-merge", ["0"], {
    configEnabled: lifecycleHooksEnabled({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir })
  }));
}
function buildLifecycleEnvelope(command, hookEntries, cwd, hookName = "post-merge") {
  const warning = hookEntries.find((entry) => entry.ran && entry.exitCode !== 0);
  const payload = {
    ok: true,
    command,
    schemaVersion: 2,
    timingMs: Math.round(performance.now()),
    data: shouldIncludeLifecycleHookEnvelope(cwd, hookName) ? { hooks: hookEntries } : {}
  };
  if (shouldIncludeLifecycleHookEnvelope(cwd, hookName)) {
    payload.status = "ok";
  }
  if (warning && shouldIncludeLifecycleHookEnvelope(cwd, hookName)) {
    payload.warning = `${warning.hook} hook exited ${warning.exitCode}`;
  }
  return `${JSON.stringify(payload)}
`;
}
function attachHookData(data, hookEntries, cwd, hookName = "post-merge") {
  if (!shouldIncludeLifecycleHookEnvelope(cwd, hookName)) {
    return data !== null && isObjectOrNull(data) ? data : {};
  }
  if (Array.isArray(data)) {
    const merged = { hooks: hookEntries, length: data.length };
    for (let index = 0; index < data.length; index += 1) {
      merged[String(index)] = /* SAFETY: asserted as JsonValue. */
      data[index];
    }
    return merged;
  }
  if (data && isObjectOrNull(data)) {
    return { ...data, hooks: hookEntries };
  }
  return { hooks: hookEntries };
}
function buildLifecycleEnvelopeFromBase(command, baseEnvelope, hookEntries, cwd, hookName = "post-merge") {
  const warning = hookEntries.find((entry) => entry.ran && entry.exitCode !== 0);
  const candidate = baseEnvelope.split(/\r?\n/).map((line) => line.trim()).filter((line) => line.length > 0).pop();
  try {
    const parsed = JSON.parse(candidate ?? baseEnvelope.trim());
    const payload = {
      ...parsed,
      data: attachHookData(parsed.data, hookEntries, cwd, hookName)
    };
    if (shouldIncludeLifecycleHookEnvelope(cwd, hookName) && parsed.ok === true) {
      payload.status = "ok";
    }
    if (warning && shouldIncludeLifecycleHookEnvelope(cwd, hookName)) {
      payload.warning = `${warning.hook} hook exited ${warning.exitCode}`;
    }
    return `${JSON.stringify(payload)}
`;
  } catch {
    return buildLifecycleEnvelope(command, hookEntries, cwd, hookName);
  }
}
async function runReconcile(ctx, opts) {
  const perf = ctx.globals.perf;
  if (!perf) {
    return withCarryGuard(ctx.workspaceDir, ctx.wtName, () => runReconcileInner(ctx, opts));
  }
  const phaseName = `${opts.label}:reconcile`;
  perf.startSpan(phaseName);
  try {
    const result = await withCarryGuard(ctx.workspaceDir, ctx.wtName, () => runReconcileInner(ctx, opts));
    perf.endSpan(phaseName, reconcilePerfPayload(result));
    return result;
  } catch (error) {
    perf.endSpan(phaseName, { outcome: "error" });
    throw error;
  }
}
function reconcilePerfPayload(result) {
  const payload = {
    outcome: "success",
    resultRecords: result.records.length
  };
  let ahead = 0;
  let behind = 0;
  let explicitUnionedPaths = 0;
  let explicitIntegratedPaths = 0;
  let explicitConflictPaths = 0;
  let scalarUnionedPaths = 0;
  let scalarIntegratedPaths = 0;
  let scalarConflictPaths = 0;
  let hasAhead = false;
  let hasBehind = false;
  let hasExplicitUnionedPaths = false;
  let hasExplicitIntegratedPaths = false;
  let hasExplicitConflictPaths = false;
  let hasScalarUnionedPaths = false;
  let hasScalarIntegratedPaths = false;
  let hasScalarConflictPaths = false;
  for (const record of result.records) {
    for (const field of record.fields) {
      switch (field.tag) {
        case "unionPath":
          explicitUnionedPaths += 1;
          hasExplicitUnionedPaths = true;
          continue;
        case "integratedPath":
          explicitIntegratedPaths += 1;
          hasExplicitIntegratedPaths = true;
          continue;
        case "conflictPath":
          explicitConflictPaths += 1;
          hasExplicitConflictPaths = true;
          continue;
      }
      if (!isRuntimeNumber(field.value)) {
        continue;
      }
      switch (field.tag) {
        case "ahead":
          ahead += field.value;
          hasAhead = true;
          break;
        case "behind":
          behind += field.value;
          hasBehind = true;
          break;
        case "unioned":
          scalarUnionedPaths += field.value;
          hasScalarUnionedPaths = true;
          break;
        case "integrated":
          scalarIntegratedPaths += field.value;
          hasScalarIntegratedPaths = true;
          break;
        case "conflicts":
          scalarConflictPaths += field.value;
          hasScalarConflictPaths = true;
          break;
      }
    }
  }
  if (hasAhead) {
    payload.ahead = ahead;
  }
  if (hasBehind) {
    payload.behind = behind;
  }
  if (hasExplicitUnionedPaths) {
    payload.unionedPaths = explicitUnionedPaths;
  } else if (hasScalarUnionedPaths) {
    payload.unionedPaths = scalarUnionedPaths;
  }
  if (hasExplicitIntegratedPaths) {
    payload.integratedPaths = explicitIntegratedPaths;
  } else if (hasScalarIntegratedPaths) {
    payload.integratedPaths = scalarIntegratedPaths;
  }
  if (hasExplicitConflictPaths) {
    payload.conflictPaths = explicitConflictPaths;
  } else if (hasScalarConflictPaths) {
    payload.conflictPaths = scalarConflictPaths;
  }
  return payload;
}
async function runReconcileInner(ctx, opts) {
  const { label } = opts;
  const head = readHeadDirect(ctx.repoRoot);
  const streams = readStreams(ctx.workspaceDir);
  const stream = currentStream(streams, ctx.wtName);
  const sidequest = activeSidequestFor(ctx.repoRoot, ctx.wtName, ctx.homeDir);
  const namedStreamBinding = stream !== DEFAULT_STREAM ? streams.streams[stream] : void 0;
  const namedStreamPullAuthorization = (() => {
    if (stream === DEFAULT_STREAM) {
      return null;
    }
    if (!namedStreamBinding?.remoteBranch) {
      return null;
    }
    const context = sidequest ? `sidequest ${sidequest.name ?? "<name>"}` : `stream ${stream}`;
    const boundRemote = namedStreamBinding.remote ?? "origin";
    const boundBranch = namedStreamBinding.remoteBranch;
    const targetBranch = namedStreamBinding.pr?.targetRef?.replace(/^refs\/heads\//, "");
    const selectedRemote = opts.remoteExplicit ? opts.remote ?? "origin" : boundRemote;
    const targetRemoteSuffix = opts.remoteExplicit && selectedRemote !== boundRemote ? ` -r ${boundRemote}` : "";
    const guidance = targetBranch && targetBranch !== boundBranch ? `Use 'sd ${label}' for the bound branch, or 'sd ${label} ${targetBranch}${targetRemoteSuffix}' for the integration target.` : `Use 'sd ${label}' for the bound branch.`;
    if (opts.remoteExplicit && selectedRemote !== boundRemote) {
      const branch2 = opts.streamBranch ? ` ${opts.streamBranch}` : "";
      return new SodaError({
        sdMessage: `soda: sd ${label}${branch2} via remote ${selectedRemote} is not authorized for ${context}; it is bound to remote ${boundRemote}.`,
        hint: guidance
      });
    }
    const target2 = opts.streamBranch ?? boundBranch;
    if (!target2 || target2 !== boundBranch && target2 !== targetBranch) {
      return new SodaError({
        sdMessage: `soda: sd ${label} ${opts.streamBranch ?? "<bound branch>"} is not authorized for ${context}.`,
        hint: guidance
      });
    }
    return {
      remote: selectedRemote,
      target: target2,
      preserveBinding: true,
      recordedTarget: targetBranch !== void 0 && target2 === targetBranch && target2 !== boundBranch
    };
  })();
  if (namedStreamPullAuthorization instanceof SodaError) {
    throw namedStreamPullAuthorization;
  }
  if (sidequest && stream !== DEFAULT_STREAM && !opts.allowSidequestNamedStream && !namedStreamPullAuthorization) {
    throw new SodaError(remoteCommandBlockedInSidequest(sidequest, label));
  }
  if (opts.fetchOnly) {
    return runFetchOnly(ctx, opts, head, stream);
  }
  if (!opts.preview && head.ref) {
    if (await recoverCarryJournal(ctx)) {
      await autoDiscoverPending(ctx.workspaceDir, ctx.wtName, ctx.repoRoot);
    }
    healCarriedConflicts(ctx);
  }
  if (!opts.preview && mergeTransactionExists(ctx.workspaceDir, ctx.wtName)) {
    throw new SodaError({
      sdMessage: `soda: a stream merge is in progress; finalize it before reconciling again.`,
      hint: "Resolve each file ('sd resolve <file> -a <ref>'), then 'sd submit'. 'sd conflicts' lists what remains."
    });
  }
  if (!head.ref && stream !== DEFAULT_STREAM) {
    if (opts.publish && namedStreamPullAuthorization && opts.preview) {
      return previewReconcile(
        ctx,
        opts,
        namedStreamPullAuthorization.target,
        namedStreamPullAuthorization.remote,
        `refs/sd/streams/${stream}`,
        stream
      );
    }
    if (opts.publish && namedStreamPullAuthorization) {
      return reconcileBoundSidequestStream(
        ctx,
        opts,
        stream,
        namedStreamPullAuthorization.remote,
        namedStreamPullAuthorization.target
      );
    }
    if (!opts.publish) {
      const binding = readStreams(ctx.workspaceDir).streams[stream];
      const target2 = opts.streamBranch ?? binding?.remoteBranch;
      if (target2) {
        const remote2 = namedStreamPullAuthorization?.remote ?? opts.remote ?? "origin";
        const preserveBinding = namedStreamPullAuthorization?.preserveBinding ?? false;
        const recordedTarget = namedStreamPullAuthorization?.recordedTarget ?? false;
        return integrateStreamBranch(ctx, opts, stream, remote2, target2, preserveBinding, recordedTarget);
      }
    }
    return streamReconcile(ctx, opts, stream);
  }
  if (opts.streamBranch) {
    throw new SodaError({
      sdMessage: `soda: 'sd ${label} <branch>' adopts a remote branch into a named stream; you are on the default stream.`,
      hint: `Bind a remote branch with 'sd stream bind origin/<branch>', then run 'sd ${label}'.`
    });
  }
  if (!head.ref) {
    throw new SodaError({
      sdMessage: `soda: cannot ${label} on detached HEAD.`,
      hint: "Use 'sd stream switch default' to return to the default stream, or raw git to check out a branch."
    });
  }
  const branch = head.ref.replace(/^refs\/heads\//, "");
  const { remote, target, usingBinding } = resolveDefaultStreamBinding(ctx, stream, opts, branch);
  if (!hasConfiguredOrigin(ctx, remote)) {
    return upToDate(label, branch, `${remote}/${target}`);
  }
  if (opts.preview) {
    return usingBinding ? previewDefaultStreamBinding(ctx, opts, branch, remote, target) : previewReconcile(ctx, opts, branch, remote);
  }
  if (usingBinding) {
    return reconcileDefaultStreamBinding(ctx, opts, branch, remote, target);
  }
  const worktreeGuard = () => {
    if (countOpened(ctx) > 0 && !opts.force) {
      throw new SodaError({
        sdMessage: `soda: cannot ${label} with opened files. Run 'sd revert' first, or pass -f to force.`
      });
    }
  };
  let result;
  try {
    result = await withLock(ctx.workspaceDir, async () => {
      ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
      const idxPath = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
      if (fs.existsSync(idxPath)) {
        fs.rmSync(idxPath, { force: true });
      }
      return await reconcileBranch({
        repoRoot: ctx.repoRoot,
        branch,
        remote,
        fetch: true,
        scratchIndex: idxPath,
        publish: opts.publish,
        force: opts.force,
        commandLabel: label,
        worktreeGuard,
        onProgress: opts.onProgress
      });
    });
  } catch (err) {
    if (err instanceof ReconcileError && err.code === "conflict" && err.ours && err.theirs) {
      return recordDefaultBranchDivergence(ctx, opts, branch, remote, target, err.ours, err.theirs);
    }
    throw mapReconcileError(err, label);
  }
  if (result.status === "fast-forward") {
    recordHookEntry(ctx, opts);
  }
  await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
    s.lastKnownHEAD = result.newSha;
    s.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
  });
  return buildResult(result, label, opts.publish);
}
function appendReconcileDetailFields(fields, detail) {
  if (!detail) {
    return fields;
  }
  const pushScalar = (tag, value) => {
    if (value !== void 0) {
      fields.push({ tag, value });
    }
  };
  pushScalar("reason", detail.reason);
  pushScalar("current", detail.current);
  pushScalar("incoming", detail.incoming);
  pushScalar("mergeBase", detail.mergeBase);
  pushScalar("ahead", detail.ahead);
  pushScalar("behind", detail.behind);
  pushScalar("transactionId", detail.transactionId);
  pushScalar("publishPlan", detail.publishPlan);
  pushScalar("bindingRemote", detail.bindingRemote);
  pushScalar("bindingRemoteBranch", detail.bindingRemoteBranch);
  pushScalar("defaultBranchPresent", detail.defaultBranchPresent);
  for (const p of detail.unionedPaths ?? []) {
    fields.push({ tag: "unionPath", value: p });
  }
  for (const p of detail.integratedPaths ?? []) {
    fields.push({ tag: "integratedPath", value: p });
  }
  for (const p of detail.conflictPaths ?? []) {
    fields.push({ tag: "conflictPath", value: p });
  }
  return fields;
}
function repairReason() {
  return "default-stream-divergence";
}
function repairAction(ours, theirs, previousRemoteTip, repoRoot) {
  if (!theirs) {
    return "refuse";
  }
  if (theirs === ours) {
    return "up-to-date";
  }
  if (isAncestor(theirs, ours, repoRoot)) {
    return "ahead";
  }
  if (isAncestor(ours, theirs, repoRoot)) {
    return "fast-forward";
  }
  if (previousRemoteTip && previousRemoteTip !== theirs && isAncestor(previousRemoteTip, ours, repoRoot)) {
    return "ahead";
  }
  if (previousRemoteTip && previousRemoteTip !== ours && isAncestor(ours, previousRemoteTip, repoRoot)) {
    return "fast-forward";
  }
  return "refuse";
}
function buildRepairRefusedResult(label, branch, remote, target, upstream, reason, text, detail) {
  const rs = new ResultSet(label);
  const fields = [
    { tag: "status", value: "refused" },
    { tag: "branch", value: branch },
    { tag: "remote", value: remote },
    { tag: "branchTarget", value: target },
    { tag: "upstream", value: upstream },
    { tag: "worktreeUpdated", value: false },
    { tag: "published", value: false },
    { tag: "pushed", value: false }
  ];
  const detailWithoutReason = detail ? { ...detail, reason: void 0 } : void 0;
  appendReconcileDetailFields(fields, detailWithoutReason);
  fields.push({ tag: "reason", value: reason });
  rs.addRecord(fields, text);
  return rs;
}
function repairBranchSafetyRefusal(label, head, binding, branch, remote, target, upstream) {
  const expectedBranch = binding?.remoteBranch ?? branch;
  if (head.ref && head.ref.startsWith("refs/heads/")) {
    const actualBranch = head.ref.replace(/^refs\/heads\//, "");
    if (actualBranch !== expectedBranch) {
      return buildRepairRefusedResult(
        label,
        branch,
        remote,
        target,
        upstream,
        "branch-safety",
        `Refused to repair ${branch} because the default stream expects local branch ${expectedBranch}.`,
        {
          reason: "branch-safety",
          current: actualBranch,
          incoming: null,
          mergeBase: null,
          ahead: 0,
          behind: 0,
          publishPlan: `Local branch ${actualBranch} is not the expected repair branch ${expectedBranch}.`,
          bindingRemote: remote,
          bindingRemoteBranch: target
        }
      );
    }
    return null;
  }
  if (!head.ref) {
    return buildRepairRefusedResult(
      label,
      branch,
      remote,
      target,
      upstream,
      "branch-safety",
      `Refused to repair ${branch} because the default stream expects local branch ${expectedBranch}.`,
      {
        reason: "branch-safety",
        current: "HEAD",
        incoming: null,
        mergeBase: null,
        ahead: 0,
        behind: 0,
        publishPlan: `Detached HEAD is not the expected repair branch ${expectedBranch}.`,
        bindingRemote: remote,
        bindingRemoteBranch: target
      }
    );
  }
  return null;
}
async function previewDefaultStreamRepair(ctx, opts) {
  const head = readHeadDirect(ctx.repoRoot);
  const branch = head.ref ? head.ref.replace(/^refs\/heads\//, "") : "HEAD";
  const streams = readStreams(ctx.workspaceDir);
  const binding = streams.streams[DEFAULT_STREAM];
  const remote = binding?.remote ?? "origin";
  const target = binding?.remoteBranch ?? branch;
  const upstream = `${remote}/${target}`;
  const ours = head.sha;
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: local branch ${branch} has no commits.` });
  }
  const branchSafetyFailure = repairBranchSafetyRefusal(opts.label, head, binding, branch, remote, target, upstream);
  if (branchSafetyFailure) {
    return branchSafetyFailure;
  }
  const previousRemoteTip = revParse(`refs/remotes/${remote}/${target}`, ctx.repoRoot);
  const fr = fetchUpstream(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity."
    });
  }
  if (fr.kind === "missing" || fr.tip === null) {
    const rs2 = new ResultSet(opts.label);
    const fields2 = [
      { tag: "status", value: "preview" },
      { tag: "branch", value: branch },
      { tag: "remote", value: remote },
      { tag: "branchTarget", value: target },
      { tag: "upstream", value: upstream },
      { tag: "worktreeUpdated", value: false },
      { tag: "published", value: false },
      { tag: "pushed", value: false }
    ];
    appendReconcileDetailFields(fields2, {
      reason: repairReason(),
      current: ours,
      incoming: null,
      mergeBase: null,
      ahead: countCommits("HEAD", ctx.repoRoot),
      behind: 0,
      publishPlan: `${branch} has no remote repair target at ${upstream}.`,
      bindingRemote: remote,
      bindingRemoteBranch: target
    });
    rs2.addRecord(fields2, `${branch} has no remote repair target at ${upstream}.`);
    return rs2;
  }
  const theirs = fr.tip;
  const detail = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
  const action = repairAction(ours, theirs, previousRemoteTip, ctx.repoRoot);
  const rs = new ResultSet(opts.label);
  const fields = [
    { tag: "status", value: "preview" },
    { tag: "branch", value: branch },
    { tag: "remote", value: remote },
    { tag: "branchTarget", value: target },
    { tag: "upstream", value: upstream },
    { tag: "worktreeUpdated", value: false },
    { tag: "published", value: false },
    { tag: "pushed", value: false }
  ];
  appendReconcileDetailFields(fields, {
    reason: repairReason(),
    current: detail.current,
    incoming: detail.incoming,
    mergeBase: detail.mergeBase,
    ahead: detail.ahead,
    behind: detail.behind,
    publishPlan: bindingPublishPlan(opts, action, branch, upstream),
    bindingRemote: remote,
    bindingRemoteBranch: target,
    unionedPaths: detail.unionedPaths,
    integratedPaths: detail.theirsOnlyPaths,
    conflictPaths: detail.conflictPaths
  });
  rs.addRecord(fields, previewDefaultStreamBindingText(branch, upstream, action, {
    reason: repairReason(),
    current: detail.current,
    incoming: detail.incoming,
    mergeBase: detail.mergeBase,
    ahead: detail.ahead,
    behind: detail.behind,
    publishPlan: bindingPublishPlan(opts, action, branch, upstream),
    bindingRemote: remote,
    bindingRemoteBranch: target,
    unionedPaths: detail.unionedPaths,
    integratedPaths: detail.theirsOnlyPaths,
    conflictPaths: detail.conflictPaths
  }));
  return rs;
}
async function executeDefaultStreamRepair(ctx, opts) {
  const head = readHeadDirect(ctx.repoRoot);
  const branch = head.ref ? head.ref.replace(/^refs\/heads\//, "") : "HEAD";
  const streams = readStreams(ctx.workspaceDir);
  const binding = streams.streams[DEFAULT_STREAM];
  const remote = binding?.remote ?? "origin";
  const target = binding?.remoteBranch ?? branch;
  const upstream = `${remote}/${target}`;
  const ours = head.sha;
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: local branch ${branch} has no commits.` });
  }
  const branchSafetyFailure = repairBranchSafetyRefusal(opts.label, head, binding, branch, remote, target, upstream);
  if (branchSafetyFailure) {
    return branchSafetyFailure;
  }
  const previousRemoteTip = revParse(`refs/remotes/${remote}/${target}`, ctx.repoRoot);
  const fr = fetchUpstream(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity."
    });
  }
  if (fr.kind === "missing" || fr.tip === null) {
    return buildRepairRefusedResult(
      opts.label,
      branch,
      remote,
      target,
      upstream,
      repairReason(),
      `${branch} has no remote repair target at ${upstream}.`,
      {
        reason: repairReason(),
        current: ours,
        incoming: null,
        mergeBase: null,
        ahead: countCommits("HEAD", ctx.repoRoot),
        behind: 0,
        publishPlan: `${branch} has no remote repair target at ${upstream}.`,
        bindingRemote: remote,
        bindingRemoteBranch: target
      }
    );
  }
  const theirs = fr.tip;
  const status = pal.index.statusPorcelain(ctx.repoRoot).stdout.trim();
  if (status.length > 0) {
    const detail2 = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
    return buildRepairRefusedResult(
      opts.label,
      branch,
      remote,
      target,
      upstream,
      repairReason(),
      `Refused to repair ${branch} because the worktree has local changes.`,
      {
        reason: repairReason(),
        current: detail2.current,
        incoming: detail2.incoming,
        mergeBase: detail2.mergeBase,
        ahead: detail2.ahead,
        behind: detail2.behind,
        publishPlan: bindingPublishPlan(opts, "refuse", branch, upstream),
        bindingRemote: remote,
        bindingRemoteBranch: target,
        unionedPaths: detail2.unionedPaths,
        conflictPaths: detail2.conflictPaths
      }
    );
  }
  const detail = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
  const action = repairAction(ours, theirs, previousRemoteTip, ctx.repoRoot);
  if (action === "refuse") {
    return recordDefaultBranchDivergence(ctx, opts, branch, remote, target, ours, theirs, {
      reason: repairReason(),
      current: detail.current,
      incoming: detail.incoming,
      mergeBase: detail.mergeBase,
      ahead: detail.ahead,
      behind: detail.behind,
      bindingRemote: remote,
      bindingRemoteBranch: target,
      unionedPaths: detail.unionedPaths,
      conflictPaths: detail.conflictPaths
    }, opts.publish ? "sync-step" : "pull");
  }
  const published = opts.publish && action === "ahead" ? await publishDefaultStreamBinding(ctx, remote, target, ours) : false;
  if (action === "fast-forward") {
    const ff = await fastForwardHealingPhantoms(theirs, ctx.repoRoot);
    if (ff.status !== 0) {
      throw new SodaError({
        sdMessage: `soda: sd ${opts.label}: cannot fast-forward ${branch} to ${upstream}: ${ff.stderr.trim()}`
      });
    }
    recordHookEntry(ctx, opts);
  }
  await mutateStreams(ctx.workspaceDir, (s) => {
    const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
    st.remote = remote;
    st.remoteBranch = target;
    updateStreamPrBinding(st, target, s.defaultBranch, action === "fast-forward" ? theirs : ours);
    s.streams[DEFAULT_STREAM] = st;
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
    s.lastKnownHEAD = action === "fast-forward" ? theirs : ours;
    s.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
  });
  return defaultStreamBindingRecord(
    ctx,
    opts.label,
    branch,
    remote,
    target,
    action === "fast-forward" ? theirs : ours,
    action,
    action === "fast-forward",
    published,
    action === "fast-forward" ? `Integrated ${upstream} into ${branch} at ${theirs}.` : action === "ahead" ? `local branch ${branch} is ahead of ${upstream}` : `${branch} is up to date with ${upstream}`,
    {
      reason: repairReason(),
      current: detail.current,
      incoming: detail.incoming,
      mergeBase: detail.mergeBase,
      ahead: detail.ahead,
      behind: detail.behind,
      bindingRemote: remote,
      bindingRemoteBranch: target,
      unionedPaths: detail.unionedPaths,
      conflictPaths: detail.conflictPaths
    },
    [{ tag: "pushed", value: published }]
  );
}
function bindingPublishPlan(opts, action, branch, upstream) {
  switch (action) {
    case "up-to-date":
      return `${branch} already matches ${upstream}; no repair or publish is needed.`;
    case "ahead":
      return opts.publish ? `Would publish the current local tip of ${branch} to ${upstream} without a repair transaction.` : `${branch} is already ahead of ${upstream}; no publish would occur.`;
    case "fast-forward":
      return opts.publish ? `Would fast-forward ${branch} to ${upstream}; publish is a no-op because the remote already has the incoming tip.` : `Would fast-forward ${branch} to ${upstream} locally.`;
    case "refuse":
      return opts.publish ? `Would record a durable repair transaction. After resolve and verification, 'sd continue' would finalize and publish the repair to ${upstream}.` : `Would record a durable repair transaction. After resolve and verification, run 'sd continue' to finalize the repair locally.`;
  }
}
function previewDefaultStreamBindingText(branch, upstream, action, detail) {
  if (action === "up-to-date") {
    return `${branch} is up to date with ${upstream}.`;
  }
  if (action === "ahead") {
    return `${branch} is ahead of ${upstream}.`;
  }
  if (action === "fast-forward") {
    return `Would fast-forward ${branch} to ${upstream}.`;
  }
  const parts = [];
  if ((detail.unionedPaths?.length ?? 0) > 0) {
    parts.push(`${detail.unionedPaths.length} path(s) would union`);
  }
  if ((detail.conflictPaths?.length ?? 0) > 0) {
    parts.push(`${detail.conflictPaths.length} path(s) would conflict`);
  }
  const middle = parts.length > 0 ? `; ${parts.join("; ")}` : "";
  return `Would record a repair transaction for ${branch} against ${upstream} because the local branch and remote branch have diverged${middle}.`;
}
function previewDefaultStreamBinding(ctx, opts, branch, remote, target) {
  const upstream = `${remote}/${target}`;
  const fr = fetchUpstream(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity."
    });
  }
  const ours = revParse("HEAD", ctx.repoRoot);
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: sd ${opts.label}: local branch ${branch} has no commits.` });
  }
  if (fr.kind === "missing" || fr.tip === null) {
    const ahead = countCommits("HEAD", ctx.repoRoot);
    const rs2 = new ResultSet(opts.label);
    const fields2 = [
      { tag: "status", value: "preview" },
      { tag: "branch", value: branch },
      { tag: "remote", value: remote },
      { tag: "branchTarget", value: target },
      { tag: "upstream", value: upstream },
      { tag: "worktreeUpdated", value: false },
      { tag: "published", value: false }
    ];
    appendReconcileDetailFields(fields2, {
      current: ours,
      incoming: null,
      mergeBase: null,
      ahead,
      behind: 0,
      publishPlan: missingUpstreamText(opts, branch, upstream, ahead),
      bindingRemote: remote,
      bindingRemoteBranch: target
    });
    rs2.addRecord(fields2, missingUpstreamText(opts, branch, upstream, ahead));
    return rs2;
  }
  const theirs = fr.tip;
  if (!theirs) {
    return upToDate(opts.label, branch, upstream);
  }
  const detail = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
  const action = theirs === ours ? "up-to-date" : isAncestor(theirs, ours, ctx.repoRoot) ? "ahead" : isAncestor(ours, theirs, ctx.repoRoot) ? "fast-forward" : "refuse";
  const rs = new ResultSet(opts.label);
  const fields = [
    { tag: "status", value: "preview" },
    { tag: "branch", value: branch },
    { tag: "remote", value: remote },
    { tag: "branchTarget", value: target },
    { tag: "upstream", value: upstream },
    { tag: "worktreeUpdated", value: false },
    { tag: "published", value: false }
  ];
  const reconcileDetail = {
    current: detail.current,
    incoming: detail.incoming,
    mergeBase: detail.mergeBase,
    ahead: detail.ahead,
    behind: detail.behind,
    publishPlan: bindingPublishPlan(opts, action, branch, upstream),
    bindingRemote: remote,
    bindingRemoteBranch: target,
    unionedPaths: detail.unionedPaths,
    conflictPaths: detail.conflictPaths
  };
  if (action === "refuse") {
    reconcileDetail.reason = "default stream and remote branch have diverged";
  }
  appendReconcileDetailFields(fields, reconcileDetail);
  rs.addRecord(fields, previewDefaultStreamBindingText(branch, upstream, action, {
    reason: action === "refuse" ? "default stream and remote branch have diverged" : void 0,
    current: detail.current,
    incoming: detail.incoming,
    mergeBase: detail.mergeBase,
    ahead: detail.ahead,
    behind: detail.behind,
    publishPlan: bindingPublishPlan(opts, action, branch, upstream),
    bindingRemote: remote,
    bindingRemoteBranch: target,
    unionedPaths: detail.unionedPaths,
    conflictPaths: detail.conflictPaths
  }));
  return rs;
}
function resolveDefaultStreamBinding(ctx, stream, opts, branch) {
  const binding = stream === DEFAULT_STREAM ? readStreams(ctx.workspaceDir).streams[DEFAULT_STREAM] : void 0;
  const target = stream === DEFAULT_STREAM && binding?.remoteBranch ? binding.remoteBranch : branch;
  const remote = !opts.remoteExplicit && binding?.remote ? binding.remote : opts.remote ?? "origin";
  return { remote, target, usingBinding: stream === DEFAULT_STREAM && binding?.remoteBranch !== void 0 };
}
async function reconcileDefaultStreamBinding(ctx, opts, branch, remote, target) {
  const upstream = `${remote}/${target}`;
  const label = opts.label;
  const emit = (phase, message, details = {}) => {
    opts.onProgress?.({ command: label, phase, message, ...details });
  };
  const ours = revParse("HEAD", ctx.repoRoot);
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: local branch ${branch} has no commits.` });
  }
  emit("fetch", `fetching ${upstream}`);
  const fr = await fetchUpstreamAsync(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity."
    });
  }
  if (fr.kind === "missing" || fr.tip === null) {
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
      st.remote = remote;
      st.remoteBranch = target;
      s.streams[DEFAULT_STREAM] = st;
    });
    return upToDate(opts.label, branch, upstream);
  }
  emit("classify", `comparing local branch with ${upstream}`);
  const theirs = fr.tip;
  const action = theirs === ours ? "up-to-date" : isAncestor(theirs, ours, ctx.repoRoot) ? "ahead" : isAncestor(ours, theirs, ctx.repoRoot) ? "fast-forward" : "refuse";
  const streams = readStreams(ctx.workspaceDir);
  const bindingBase = {
    bindingRemote: remote,
    bindingRemoteBranch: target,
    defaultBranchPresent: Object.prototype.hasOwnProperty.call(streams, "defaultBranch")
  };
  if (action === "refuse") {
    const detail = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
    return recordDefaultBranchDivergence(ctx, opts, branch, remote, target, ours, theirs, {
      reason: "default-stream-binding-diverged",
      ...bindingBase,
      current: detail.current,
      incoming: detail.incoming,
      mergeBase: detail.mergeBase,
      ahead: detail.ahead,
      behind: detail.behind,
      unionedPaths: detail.unionedPaths,
      integratedPaths: detail.theirsOnlyPaths,
      conflictPaths: detail.conflictPaths
    });
  }
  const bindingDetail = {
    current: ours,
    incoming: theirs,
    mergeBase: (
      /* SAFETY: asserted as string | null. */
      null
    ),
    ahead: revListCount(theirs, ours, ctx.repoRoot),
    behind: revListCount(ours, theirs, ctx.repoRoot),
    ...bindingBase,
    unionedPaths: (
      /* SAFETY: asserted as string[]. */
      []
    ),
    integratedPaths: (
      /* SAFETY: asserted as string[]. */
      []
    ),
    conflictPaths: (
      /* SAFETY: asserted as string[]. */
      []
    )
  };
  if (action === "ahead") {
    const published2 = opts.publish ? await publishDefaultStreamBinding(ctx, remote, target, ours, emit) : false;
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
      st.remote = remote;
      st.remoteBranch = target;
      updateStreamPrBinding(st, target, s.defaultBranch, ours);
      s.streams[DEFAULT_STREAM] = st;
    });
    return defaultStreamBindingRecord(
      ctx,
      opts.label,
      branch,
      remote,
      target,
      ours,
      published2 ? "already-ahead" : action,
      false,
      published2,
      published2 ? `Published ${branch} to ${upstream} at ${ours}.` : `local branch ${branch} is ahead of ${upstream}`,
      bindingDetail
    );
  }
  if (action === "up-to-date") {
    if (opts.publish) {
      await publishDefaultStreamBinding(ctx, remote, target, ours, emit);
    }
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
      st.remote = remote;
      st.remoteBranch = target;
      updateStreamPrBinding(st, target, s.defaultBranch, ours);
      s.streams[DEFAULT_STREAM] = st;
    });
    return defaultStreamBindingRecord(
      ctx,
      opts.label,
      branch,
      remote,
      target,
      ours,
      action,
      false,
      opts.publish,
      `${branch} is up to date with ${upstream}`,
      bindingDetail
    );
  }
  if (countOpened(ctx) > 0 && !opts.force) {
    throw new SodaError({
      sdMessage: `soda: cannot ${opts.label} with opened files. Run 'sd revert' first, or pass -f to force.`
    });
  }
  const ff = opts.force ? await pal.worktree.resetHardAsync(theirs, ctx.repoRoot) : await fastForwardHealingPhantoms(theirs, ctx.repoRoot);
  if (ff.status !== 0) {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: cannot fast-forward ${branch} to ${upstream}: ${ff.stderr.trim()}`
    });
  }
  recordHookEntry(ctx, opts);
  const published = opts.publish ? await publishDefaultStreamBinding(ctx, remote, target, theirs, emit) : false;
  await mutateStreams(ctx.workspaceDir, (s) => {
    const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
    st.remote = remote;
    st.remoteBranch = target;
    updateStreamPrBinding(st, target, s.defaultBranch, theirs);
    s.streams[DEFAULT_STREAM] = st;
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (st) => {
    st.lastKnownHEAD = theirs;
    st.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
  });
  return defaultStreamBindingRecord(
    ctx,
    opts.label,
    branch,
    remote,
    target,
    theirs,
    "fast-forward",
    true,
    published,
    `Integrated ${upstream} into ${branch} at ${theirs}.`,
    bindingDetail
  );
}
async function publishDefaultStreamBinding(ctx, remote, target, ours, emit) {
  emit?.("push", `publishing to ${remote}/${target}`);
  const pr = await pushFfAsync(remote, ours, target, ctx.repoRoot);
  if (pr.kind === "retry") {
    throw new SodaError({
      sdMessage: `soda: push to ${remote}/${target} was rejected: the remote advanced.`,
      hint: "Run sd pull (to keep your commits) or sd sync (to reconcile and publish) first."
    });
  }
  if (pr.kind !== "ok") {
    throw new SodaError({ sdMessage: pushFailedMessage("push", remote, target, pr.stderr) });
  }
  await mutateStreams(ctx.workspaceDir, (s) => {
    const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
    st.remote = remote;
    st.remoteBranch = target;
    st.lastPushedTip = ours;
    updateStreamPrBinding(st, target, s.defaultBranch, ours);
    s.streams[DEFAULT_STREAM] = st;
  });
  return true;
}
function defaultStreamBindingRecord(ctx, label, branch, remote, target, tip, action, worktreeUpdated, published, text, detail, extraFields = []) {
  const rs = new ResultSet(label);
  const fields = [
    { tag: "status", value: action },
    { tag: "branch", value: branch },
    { tag: "remote", value: remote },
    { tag: "branchTarget", value: target },
    { tag: "upstream", value: `${remote}/${target}` },
    { tag: "tip", value: tip },
    { tag: "worktreeUpdated", value: worktreeUpdated },
    { tag: "published", value: published },
    ...extraFields
  ];
  appendReconcileDetailFields(fields, detail);
  const eventId = ctx.globals.journalEventId;
  if (eventId) {
    fields.push({ tag: "eventId", value: eventId });
  }
  rs.addRecord(fields, text);
  return rs;
}
function normalizeRepoPath(value) {
  return path2.posix.normalize(value.replace(/\\/g, "/"));
}
function foldFootprint(repoRoot, base, ours, theirs) {
  const paths = /* @__PURE__ */ new Set();
  const addDiff = (left, right) => {
    const diff = pal.diff.nameStatusZBetween(left, right, repoRoot);
    if (diff.status !== 0) {
      throw new Error(`fold footprint diff ${left}..${right} failed: ${diff.stderr.trim()}`);
    }
    const parts = diff.stdout.split("\0");
    for (let i = 0; i < parts.length - 1; i += 2) {
      const rel = parts[i + 1];
      if (rel) {
        paths.add(normalizeRepoPath(rel));
      }
    }
  };
  addDiff(base, ours);
  addDiff(base, theirs);
  return paths;
}
function countOpened(ctx) {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  return Object.values(pending.changelists).reduce((n, ch) => n + ch.files.length, 0);
}
function countOpenedInAffectedPaths(ctx, affectedPaths) {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  let count = 0;
  for (const ch of Object.values(pending.changelists)) {
    for (const file of ch.files) {
      const rel = normalizeRepoPath(path2.relative(ctx.repoRoot, file.workspacePath));
      if (affectedPaths.has(rel)) {
        count += 1;
      }
    }
  }
  return count;
}
async function reconcileBoundSidequestStream(ctx, opts, stream, remote, target) {
  if (!hasConfiguredOrigin(ctx, remote)) {
    throw new SodaError({
      sdMessage: "soda: no remote 'origin' configured.",
      hint: "Add a remote, or pass -r <remote> to name one."
    });
  }
  const streamRef = `refs/sd/streams/${stream}`;
  const streamTip = revParse(streamRef, ctx.repoRoot);
  const headTip = revParse("HEAD", ctx.repoRoot);
  if (!streamTip || !headTip) {
    throw new SodaError({ sdMessage: `soda: stream ${stream} has no commits.` });
  }
  if (streamTip !== headTip) {
    throw new SodaError({
      sdMessage: `soda: sidequest worktree HEAD does not match stream ${stream}.`,
      hint: "Run 'sd status' to inspect the sidequest before syncing."
    });
  }
  const worktreeGuard = () => {
    if (countOpened(ctx) > 0 && !opts.force) {
      throw new SodaError({
        sdMessage: `soda: cannot ${opts.label} stream ${stream} with opened files.`,
        hint: "Run 'sd revert' first, or pass -f to force."
      });
    }
  };
  let result;
  try {
    result = await withLock(ctx.workspaceDir, async () => {
      ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
      const idxPath = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
      if (fs.existsSync(idxPath)) {
        fs.rmSync(idxPath, { force: true });
      }
      return reconcileBranch({
        repoRoot: ctx.repoRoot,
        branch: target,
        remote,
        localRef: streamRef,
        advanceLocal: async (nextSha, previousSha) => {
          const ff = opts.force ? await pal.worktree.resetHardAsync(nextSha, ctx.repoRoot) : await fastForwardHealingPhantoms(nextSha, ctx.repoRoot);
          if (ff.status !== 0) {
            throw new ReconcileError(
              "worktree-blocked",
              `sd ${opts.label}: cannot update stream ${stream}: ${ff.stderr.trim()}`
            );
          }
          updateRefCas(streamRef, nextSha, previousSha, ctx.repoRoot);
        },
        fetch: true,
        scratchIndex: idxPath,
        publish: true,
        force: opts.force,
        commandLabel: opts.label,
        worktreeGuard,
        onProgress: opts.onProgress
      });
    });
  } catch (err) {
    if (err instanceof ReconcileError && err.code === "conflict" && err.ours && err.theirs) {
      return recordBranchDivergence(ctx, opts, stream, target, remote, err.ours, err.theirs, true);
    }
    throw mapReconcileError(err, opts.label);
  }
  if (result.worktreeUpdated) {
    recordHookEntry(ctx, opts);
  }
  await mutateStreams(ctx.workspaceDir, (s) => {
    const st = s.streams[stream];
    if (!st) {
      throw new Error(`internal: missing stream ${stream} after bound sync`);
    }
    st.tip = result.newSha;
    st.remote = remote;
    st.remoteBranch = target;
    st.lastPushedTip = result.newSha;
    if (st.pr) {
      st.pr.sourceRef = reviewRef(target);
      st.pr.lastSeenRemoteTip = result.newSha;
      st.pr.updatedAt = (/* @__PURE__ */ new Date()).toISOString();
    }
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (st) => {
    st.lastKnownHEAD = result.newSha;
    st.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
  });
  return buildResult(result, opts.label, true, stream);
}
async function integrateStreamBranch(ctx, opts, stream, remote, target, preserveBinding = false, recordedTarget = false) {
  const upstream = `${remote}/${target}`;
  if (!hasConfiguredOrigin(ctx, remote)) {
    throw new SodaError({
      sdMessage: "soda: no remote 'origin' configured.",
      hint: "Add a remote, or pass -r <remote> to name one."
    });
  }
  const ours = revParse("HEAD", ctx.repoRoot);
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: stream ${stream} has no commits.` });
  }
  const fr = fetchUpstream(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity."
    });
  }
  if (fr.kind === "missing" || fr.tip === null) {
    if (opts.streamBranch) {
      const pushFlag = remote === "origin" ? "" : `-r ${remote} `;
      throw new SodaError({
        sdMessage: `soda: ${upstream} does not exist.`,
        hint: `Publish it first with 'sd push ${pushFlag}${target}', or name an existing branch.`
      });
    }
    return streamIntegrateRecord(opts.label, stream, target, remote, ours, "up-to-date", false);
  }
  const theirs = fr.tip;
  let action;
  if (theirs === ours) {
    action = "up-to-date";
  } else if (isAncestor(theirs, ours, ctx.repoRoot)) {
    action = "ahead";
  } else if (isAncestor(ours, theirs, ctx.repoRoot)) {
    action = "fast-forward";
  } else {
    action = "refuse";
  }
  if (opts.preview) {
    return streamIntegrateRecord(
      opts.label,
      stream,
      target,
      remote,
      theirs,
      action,
      false,
      recordedTarget && action === "fast-forward"
    );
  }
  if (action === "refuse") {
    return recordBranchDivergence(ctx, opts, stream, target, remote, ours, theirs, preserveBinding, recordedTarget);
  }
  let worktreeUpdated = false;
  if (action === "fast-forward") {
    if (countOpened(ctx) > 0 && !opts.force) {
      throw new SodaError({
        sdMessage: `soda: cannot ${opts.label} stream ${stream} with opened files.`,
        hint: "Run 'sd revert' first, or pass -f to force."
      });
    }
    const ff = opts.force ? await pal.worktree.resetHardAsync(theirs, ctx.repoRoot) : await fastForwardHealingPhantoms(theirs, ctx.repoRoot);
    if (ff.status !== 0) {
      throw new SodaError({
        sdMessage: `soda: sd ${opts.label}: cannot fast-forward stream ${stream} to ${upstream}: ${ff.stderr.trim()}`
      });
    }
    recordHookEntry(ctx, opts);
    pal.refs.updateRef(`refs/sd/streams/${stream}`, theirs, ctx.repoRoot);
    worktreeUpdated = true;
  }
  if (preserveBinding) {
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[stream];
      if (st) {
        if (action === "fast-forward") {
          st.tip = theirs;
        }
        if (!recordedTarget && st.pr) {
          st.pr.lastSeenRemoteTip = theirs;
          st.pr.updatedAt = (/* @__PURE__ */ new Date()).toISOString();
        }
      }
    });
  } else {
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[stream] ?? { name: stream, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
      st.remote = remote;
      st.remoteBranch = target;
      updateStreamPrBinding(st, target, s.defaultBranch, theirs);
      if (action === "fast-forward") {
        st.tip = theirs;
      }
      s.streams[stream] = st;
    });
  }
  if (worktreeUpdated) {
    await mutateState(ctx.workspaceDir, ctx.wtName, (st) => {
      st.lastKnownHEAD = theirs;
      st.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
    });
  }
  return streamIntegrateRecord(
    opts.label,
    stream,
    target,
    remote,
    theirs,
    action,
    worktreeUpdated,
    recordedTarget && action === "fast-forward"
  );
}
async function recordMerge(ctx, p) {
  const normalizedAffectedPaths = p.affectedPaths ? new Set([...p.affectedPaths].map(normalizeRepoPath)) : void 0;
  const openedCount = normalizedAffectedPaths ? countOpenedInAffectedPaths(ctx, normalizedAffectedPaths) : countOpened(ctx);
  if (openedCount > 0 && !p.force) {
    throw new SodaError({
      sdMessage: `soda: cannot ${p.label} into a merge with opened files.`,
      hint: "Run 'sd revert' first, or pass -f to force."
    });
  }
  const base = mergeBaseOf(ctx.repoRoot, p.ours, p.theirs);
  if (!base) {
    throw new SodaError({
      sdMessage: `soda: ${p.currentRef.name} and ${p.otherRef.name} have no common ancestor.`,
      hint: "These histories are unrelated; soda cannot merge them."
    });
  }
  ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
  const scratchIndex = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
  const conflicts = await withLock(ctx.workspaceDir, async () => {
    const merge = await mergeCommits(ctx.repoRoot, { base, ours: p.ours, theirs: p.theirs }, scratchIndex);
    if (normalizedAffectedPaths) {
      const writePaths = /* @__PURE__ */ new Set();
      for (const w of merge.cleanWrites) {
        writePaths.add(normalizeRepoPath(w.path));
      }
      for (const conflict of merge.conflicts) {
        writePaths.add(normalizeRepoPath(conflict.path));
      }
      for (const writePath of writePaths) {
        if (!normalizedAffectedPaths.has(writePath)) {
          throw new Error(`internal: recordMerge wrote outside affectedPaths (${writePath})`);
        }
      }
    }
    const now = (/* @__PURE__ */ new Date()).toISOString();
    const cache = readResolutionCache(ctx.workspaceDir);
    const cachedWrites = [];
    const cacheTreeEdits = [];
    const unresolved = [];
    const chunkLabels = { ours: p.currentRef?.ref, theirs: p.otherRef?.ref };
    for (const c of merge.conflicts) {
      const hit = lookupInCache(cache, c.tripleHash);
      if (hit) {
        const bytes = hit.resolution === null ? null : Buffer.from(hit.resolution, "base64");
        cachedWrites.push({ path: c.path, bytes, mode: hit.mode });
        if (bytes === null) {
          cacheTreeEdits.push({ path: c.path, entry: null });
        } else {
          cacheTreeEdits.push({ path: c.path, mode: hit.mode ?? "100644", bytes });
        }
        continue;
      }
      const pre = preResolveChunks(ctx.repoRoot, cache, c, chunkLabels);
      if (pre.kind === "full") {
        const mode = c.oursMode ?? c.theirsMode ?? "100644";
        cachedWrites.push({ path: c.path, bytes: pre.bytes, mode });
        cacheTreeEdits.push({ path: c.path, mode, bytes: pre.bytes });
      } else if (pre.kind === "partial") {
        unresolved.push({ c, decisions: pre.decisions, markerBytes: pre.markerBytes });
      } else {
        unresolved.push({ c, markerBytes: c.markerBytes });
      }
    }
    const partialTree = cacheTreeEdits.length > 0 ? buildTree(ctx.repoRoot, merge.tree, cacheTreeEdits, scratchIndex) : merge.tree;
    const records = unresolved.map(({ c, decisions, markerBytes }) => {
      const record = {
        path: c.path,
        cls: ["default"],
        base: c.base,
        ours: c.ours,
        theirs: c.theirs,
        baseMode: c.baseMode,
        oursMode: c.oursMode,
        theirsMode: c.theirsMode,
        materialized: markerBytes.toString("base64"),
        viewFlushed: false,
        createdAt: now,
        origin: p.origin,
        currentRef: p.currentRef,
        otherRef: p.otherRef,
        tripleHash: c.tripleHash
      };
      if (decisions) {
        record.decisions = decisions;
      }
      return record;
    });
    const conflictsVersion = records.some((r) => r.decisions) ? 3 : 2;
    writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: conflictsVersion, conflicts: records });
    const txn = {
      version: 2,
      id: crypto.randomUUID(),
      origin: p.origin,
      currentCommit: p.ours,
      incomingCommit: p.theirs,
      base,
      partialTree,
      // Only the still-unresolved paths need a finalize overlay from the worktree;
      // cache-hit paths are already baked into partialTree above.
      conflictPaths: unresolved.map((u) => u.c.path),
      targetRef: p.targetRef,
      remote: p.remote,
      sidequest: p.sidequest,
      createdAt: now
    };
    writeMergeTransactionDirect(ctx.workspaceDir, ctx.wtName, txn);
    const deletedPaths = /* @__PURE__ */ new Set();
    for (const w of merge.cleanWrites) {
      const abs = path2.join(ctx.repoRoot, w.path);
      if (w.bytes === null) {
        if (fs.existsSync(abs)) {
          fs.rmSync(abs);
          deletedPaths.add(w.path.split("\\").join("/"));
        }
      } else {
        writeWorktreeFiltered(ctx.repoRoot, w.path, { bytes: w.bytes });
        applyFileMode(abs, w.mode);
      }
    }
    for (const w of cachedWrites) {
      const abs = path2.join(ctx.repoRoot, w.path);
      if (w.bytes === null) {
        if (fs.existsSync(abs)) {
          fs.rmSync(abs);
          deletedPaths.add(w.path.split("\\").join("/"));
        }
      } else {
        writeWorktreeFiltered(ctx.repoRoot, w.path, { bytes: w.bytes });
        applyFileMode(abs, w.mode);
      }
    }
    pruneEmptyDirs(ctx.repoRoot, [...deletedPaths]);
    await awaitConflictBarrier(ctx.workspaceDir);
    for (const u of unresolved) {
      const abs = path2.join(ctx.repoRoot, u.c.path);
      fs.mkdirSync(path2.dirname(abs), { recursive: true });
      fs.writeFileSync(abs, u.markerBytes);
      applyFileMode(abs, u.c.oursMode ?? u.c.theirsMode);
    }
    if (records.length > 0) {
      writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
        version: conflictsVersion,
        conflicts: records.map((c) => ({ ...c, viewFlushed: true }))
      });
    }
    return records;
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (st) => {
    st.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
  });
  return { base, conflicts };
}
async function finalizeCleanDefaultBranchDivergence(ctx, opts, branch, remote, target, ours, theirs, detail) {
  const base = mergeBaseOf(ctx.repoRoot, ours, theirs);
  if (!base) {
    throw new SodaError({
      sdMessage: `soda: branch ${branch} and ${remote}/${target} have no common ancestor.`,
      hint: "These histories are unrelated; soda cannot merge them."
    });
  }
  if (countOpened(ctx) > 0 && !opts.force) {
    throw new SodaError({
      sdMessage: `soda: cannot ${opts.label} into a merge with opened files.`,
      hint: "Run 'sd revert' first, or pass -f to force."
    });
  }
  ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
  const scratchIndex = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
  const merge = await mergeCommits(ctx.repoRoot, { base, ours, theirs }, scratchIndex);
  if (merge.conflicts.length > 0) {
    return null;
  }
  const upstream = `${remote}/${target}`;
  const resolver = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
  const ct = pal.commit.commitTree(
    resolver.gitConfigArgs(),
    merge.tree,
    `sd ${opts.label}: reconcile ${branch} with ${upstream}`,
    [ours, theirs],
    { cwd: ctx.repoRoot }
  );
  if (ct.status !== 0) {
    throw new SodaError({ sdMessage: `soda: could not create reconcile commit: ${ct.stderr.trim()}` });
  }
  const merged = ct.stdout.trim();
  if (!merged) {
    throw new SodaError({ sdMessage: "soda: could not create reconcile commit." });
  }
  updateRefCas(`refs/heads/${branch}`, merged, ours, ctx.repoRoot);
  const rr = await pal.worktree.resetHardAsync(merged, ctx.repoRoot);
  if (rr.status !== 0) {
    throw new SodaError({ sdMessage: `soda: could not update worktree to reconciled tip: ${rr.stderr.trim()}` });
  }
  const published = opts.publish ? await publishDefaultStreamBinding(ctx, remote, target, merged) : false;
  await mutateStreams(ctx.workspaceDir, (s) => {
    const st = s.streams[DEFAULT_STREAM] ?? { name: DEFAULT_STREAM, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
    st.remote = remote;
    st.remoteBranch = target;
    updateStreamPrBinding(st, target, s.defaultBranch, published ? merged : theirs);
    s.streams[DEFAULT_STREAM] = st;
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (st) => {
    st.lastKnownHEAD = merged;
    st.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
  });
  return defaultStreamBindingRecord(
    ctx,
    opts.label,
    branch,
    remote,
    target,
    merged,
    "reconciled",
    true,
    published,
    published ? `Reconciled ${branch} with ${upstream} at ${merged} and published the result.` : `Reconciled ${branch} with ${upstream} locally at ${merged}.`,
    detail,
    [{ tag: "conflicts", value: 0 }]
  );
}
async function finalizeCleanStreamDivergence(ctx, opts, stream, remote, target, ours, theirs, preserveBinding, recordedTarget) {
  const base = mergeBaseOf(ctx.repoRoot, ours, theirs);
  if (!base) {
    throw new SodaError({
      sdMessage: `soda: stream ${stream} and ${remote}/${target} have no common ancestor.`,
      hint: "These histories are unrelated; soda cannot merge them."
    });
  }
  ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
  const upstream = `${remote}/${target}`;
  const merged = await withLock(ctx.workspaceDir, async () => {
    const opened = countOpened(ctx);
    if (opened > 0) {
      if (opts.force) {
        return null;
      }
      throw new SodaError({
        sdMessage: `soda: cannot ${opts.label} stream ${stream} with opened files.`,
        hint: "Run 'sd revert' first, or pass -f to force."
      });
    }
    const scratchIndex = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
    const merge = await mergeCommits(ctx.repoRoot, { base, ours, theirs }, scratchIndex);
    if (merge.conflicts.length > 0) {
      return null;
    }
    const resolver = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
    const ct = pal.commit.commitTree(
      resolver.gitConfigArgs(),
      merge.tree,
      `sd ${opts.label}: reconcile stream ${stream} with ${upstream}`,
      [ours, theirs],
      { cwd: ctx.repoRoot }
    );
    if (ct.status !== 0) {
      throw new SodaError({ sdMessage: `soda: could not create reconcile commit: ${ct.stderr.trim()}` });
    }
    const commit = ct.stdout.trim();
    if (!commit) {
      throw new SodaError({ sdMessage: "soda: could not create reconcile commit." });
    }
    updateRefCas(`refs/sd/streams/${stream}`, commit, ours, ctx.repoRoot);
    const advance = opts.force ? await pal.worktree.resetHardAsync(commit, ctx.repoRoot) : await fastForwardHealingPhantoms(commit, ctx.repoRoot);
    if (advance.status !== 0) {
      throw new SodaError({ sdMessage: `soda: could not update worktree to reconciled tip: ${advance.stderr.trim()}` });
    }
    return commit;
  });
  if (!merged) {
    return null;
  }
  await mutateStreams(ctx.workspaceDir, (streams) => {
    const state = streams.streams[stream] ?? { name: stream, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
    state.tip = merged;
    if (!preserveBinding) {
      state.remote = remote;
      state.remoteBranch = target;
      updateStreamPrBinding(state, target, streams.defaultBranch, theirs);
    } else if (!recordedTarget && state.pr) {
      state.pr.lastSeenRemoteTip = theirs;
      state.pr.updatedAt = (/* @__PURE__ */ new Date()).toISOString();
    }
    streams.streams[stream] = state;
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (state) => {
    state.lastKnownHEAD = merged;
    state.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
  });
  const rs = new ResultSet(opts.label);
  rs.addRecord(
    [
      { tag: "status", value: "merged" },
      { tag: "stream", value: stream },
      { tag: "branch", value: target },
      { tag: "remote", value: remote },
      { tag: "upstream", value: upstream },
      { tag: "commit", value: merged },
      { tag: "current", value: ours },
      { tag: "incoming", value: theirs },
      { tag: "worktreeUpdated", value: true },
      { tag: "conflicts", value: 0 }
    ],
    `Merged ${upstream} into stream ${stream} at ${merged}.`
  );
  return rs;
}
async function recordBranchDivergence(ctx, opts, stream, target, remote, ours, theirs, preserveBinding = false, recordedTarget = false) {
  const upstream = `${remote}/${target}`;
  const inspected = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
  if (inspected.conflictPaths.length === 0) {
    const finalized = await finalizeCleanStreamDivergence(
      ctx,
      opts,
      stream,
      remote,
      target,
      ours,
      theirs,
      preserveBinding,
      recordedTarget
    );
    if (finalized) {
      return finalized;
    }
  }
  const currentRef = {
    ref: stream,
    name: `stream ${stream}`,
    kind: "stream",
    location: "local",
    current: true,
    commit: ours
  };
  const otherRef = {
    ref: upstream,
    name: upstream,
    kind: "remote-branch",
    location: "remote",
    current: false,
    commit: theirs
  };
  const { conflicts: records } = await recordMerge(ctx, {
    ours,
    theirs,
    origin: opts.publishOnContinue ? "sync-step" : "branch-divergence",
    currentRef,
    otherRef,
    targetRef: `refs/sd/streams/${stream}`,
    remote: { name: remote, branch: target, observedTip: theirs },
    label: opts.label,
    force: opts.force
  });
  if (!preserveBinding) {
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[stream] ?? { name: stream, createdAt: (/* @__PURE__ */ new Date()).toISOString() };
      st.remote = remote;
      st.remoteBranch = target;
      updateStreamPrBinding(st, target, s.defaultBranch, theirs);
      s.streams[stream] = st;
    });
  } else if (!recordedTarget) {
    await mutateStreams(ctx.workspaceDir, (s) => {
      const st = s.streams[stream];
      if (st?.pr) {
        st.pr.lastSeenRemoteTip = theirs;
        st.pr.updatedAt = (/* @__PURE__ */ new Date()).toISOString();
      }
    });
  }
  if (records.length === 0) {
    const finalized = await finalizeMerge(ctx, {});
    const commit = finalized.records[0]?.fields.find((field) => field.tag === "commit")?.value;
    const rs2 = new ResultSet(opts.label);
    rs2.addRecord(
      [
        { tag: "status", value: "merged" },
        { tag: "stream", value: stream },
        { tag: "branch", value: target },
        { tag: "remote", value: remote },
        { tag: "upstream", value: upstream },
        { tag: "commit", value: commit ?? "" },
        { tag: "current", value: ours },
        { tag: "incoming", value: theirs },
        { tag: "worktreeUpdated", value: true },
        { tag: "conflicts", value: 0 }
      ],
      `Merged ${upstream} into stream ${stream} at ${commit}.`
    );
    return rs2;
  }
  const rs = new ResultSet(opts.label);
  const summary = `stream ${stream} and ${upstream} diverged: ${records.length} conflict(s) recorded. Resolve each file, then 'sd submit' to finalize the merge.`;
  rs.addRecord(
    [
      { tag: "status", value: records.length > 0 ? "conflicted" : "merged" },
      { tag: "stream", value: stream },
      { tag: "branch", value: target },
      { tag: "remote", value: remote },
      { tag: "upstream", value: upstream },
      { tag: "current", value: ours },
      { tag: "incoming", value: theirs },
      { tag: "conflicts", value: records.length }
    ],
    summary
  );
  for (const c of records) {
    rs.addRecord(
      [
        { tag: "path", value: c.path },
        { tag: "status", value: "unresolved" }
      ],
      c.path
    );
  }
  return rs;
}
async function recordDefaultBranchDivergence(ctx, opts, branch, remote, target, ours, theirs, detailOverride, origin = opts.publish ? "sync-step" : "pull") {
  const upstream = `${remote}/${target}`;
  const currentRef = {
    ref: branch,
    name: `branch ${branch}`,
    kind: "branch",
    location: "local",
    current: true,
    commit: ours
  };
  const otherRef = {
    ref: upstream,
    name: upstream,
    kind: "remote-branch",
    location: "remote",
    current: false,
    commit: theirs
  };
  const inspected = inspectReconcilePlan(ctx.repoRoot, ours, theirs);
  if (inspected.conflictPaths.length === 0) {
    const finalized = await finalizeCleanDefaultBranchDivergence(ctx, opts, branch, remote, target, ours, theirs, {
      reason: detailOverride?.reason,
      current: inspected.current,
      incoming: inspected.incoming,
      mergeBase: inspected.mergeBase,
      ahead: inspected.ahead,
      behind: inspected.behind,
      bindingRemote: detailOverride?.bindingRemote,
      bindingRemoteBranch: detailOverride?.bindingRemoteBranch,
      defaultBranchPresent: detailOverride?.defaultBranchPresent,
      unionedPaths: detailOverride?.unionedPaths ?? inspected.unionedPaths,
      integratedPaths: detailOverride?.integratedPaths ?? inspected.theirsOnlyPaths,
      conflictPaths: detailOverride?.conflictPaths ?? inspected.conflictPaths
    });
    if (finalized) {
      return finalized;
    }
  }
  const { conflicts: records } = await recordMerge(ctx, {
    ours,
    theirs,
    origin,
    currentRef,
    otherRef,
    targetRef: `refs/heads/${branch}`,
    remote: { name: remote, branch: target, observedTip: theirs },
    label: opts.label,
    force: opts.force ?? false
  });
  const transactionId = readMergeTransaction(ctx.workspaceDir, ctx.wtName)?.id ?? null;
  const rs = new ResultSet(opts.label);
  const summary = records.length > 0 ? `${branch} and ${upstream} diverged: ${records.length} conflict(s) recorded. Resolve each file, then 'sd continue' to finalize the merge.` : `${branch} and ${upstream} diverged with no conflicts. Run 'sd continue' to finalize the merge.`;
  const fields = [
    { tag: "status", value: records.length > 0 ? "conflicted" : "merged" },
    { tag: "branch", value: branch },
    { tag: "remote", value: remote },
    { tag: "branchTarget", value: target },
    { tag: "upstream", value: upstream },
    { tag: "tip", value: ours },
    { tag: "worktreeUpdated", value: true },
    { tag: "published", value: false },
    { tag: "conflicts", value: records.length }
  ];
  appendReconcileDetailFields(fields, {
    reason: detailOverride?.reason,
    current: inspected.current,
    incoming: inspected.incoming,
    mergeBase: inspected.mergeBase,
    ahead: inspected.ahead,
    behind: inspected.behind,
    transactionId,
    bindingRemote: detailOverride?.bindingRemote,
    bindingRemoteBranch: detailOverride?.bindingRemoteBranch,
    defaultBranchPresent: detailOverride?.defaultBranchPresent,
    unionedPaths: detailOverride?.unionedPaths ?? inspected.unionedPaths,
    integratedPaths: detailOverride?.integratedPaths ?? inspected.theirsOnlyPaths,
    conflictPaths: detailOverride?.conflictPaths ?? inspected.conflictPaths
  });
  const eventId = ctx.globals.journalEventId;
  if (eventId) {
    fields.push({ tag: "eventId", value: eventId });
  }
  rs.addRecord(fields, summary);
  for (const c of records) {
    rs.addRecord(
      [
        { tag: "path", value: c.path },
        { tag: "status", value: "unresolved" }
      ],
      c.path
    );
  }
  return rs;
}
function streamIntegrateRecord(label, stream, target, remote, tip, action, worktreeUpdated, targetContained = false) {
  const upstream = `${remote}/${target}`;
  const text = targetContained ? `Target ${upstream} already contains the review commits.` : action === "up-to-date" ? `stream ${stream} is up to date with ${upstream}.` : action === "ahead" ? `stream ${stream} is ahead of ${upstream}; nothing to integrate.` : action === "fast-forward" ? `Integrated ${upstream} into stream ${stream} at ${tip}.` : `stream ${stream} and ${upstream} have diverged.`;
  const rs = new ResultSet(label);
  rs.addRecord(
    [
      { tag: "status", value: targetContained ? "target-contained" : action },
      { tag: "stream", value: stream },
      { tag: "branch", value: target },
      { tag: "remote", value: remote },
      { tag: "upstream", value: upstream },
      { tag: "tip", value: tip },
      { tag: "worktreeUpdated", value: worktreeUpdated }
    ],
    text
  );
  return rs;
}
function openedEntries(ctx) {
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const seen = /* @__PURE__ */ new Map();
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const f of ch.files) {
      const repoRel = depotToRepoRel(f.depotPath);
      const existing = seen.get(repoRel);
      if (existing) {
        if (!existing.cls.includes(cl)) {
          existing.cls.push(cl);
        }
      } else {
        seen.set(repoRel, { repoRel, action: f.action, cls: [cl] });
      }
    }
  }
  return [...seen.values()];
}
function captureCarried(ctx, opened, prior) {
  const carried = [];
  for (const { repoRel, action, cls } of opened) {
    const abs = path2.join(ctx.repoRoot, repoRel);
    const liveWork = fs.existsSync(abs) ? fs.readFileSync(abs) : null;
    const liveHead = readHeadWorktreeForm(ctx.repoRoot, repoRel);
    const p = prior.get(repoRel);
    const untouchedConflict = p !== void 0 && liveWork !== null && (p.materialized != null ? liveWork.toString("base64") === p.materialized : hasConflictMarkers(liveWork));
    let work;
    let oldHead;
    if (untouchedConflict) {
      work = p.ours === null ? null : Buffer.from(p.ours, "base64");
      oldHead = p.base === null ? null : Buffer.from(p.base, "base64");
    } else {
      work = liveWork;
      oldHead = liveHead;
    }
    carried.push({ repoRel, abs, cls, action, work, oldHead, liveWork });
  }
  return carried;
}
function cleanCarried(ctx, carried) {
  for (const c of carried) {
    const liveHead = readHeadBlob(ctx.repoRoot, c.repoRel);
    if (liveHead === null) {
      if (fs.existsSync(c.abs)) {
        fs.rmSync(c.abs);
      }
    } else {
      pal.worktree.checkoutPath("HEAD", c.repoRel, ctx.repoRoot);
    }
  }
}
function carryToJournalFiles(carried) {
  return carried.map((c) => ({
    repoRel: c.repoRel,
    cls: c.cls,
    action: c.action,
    base: c.oldHead === null ? null : c.oldHead.toString("base64"),
    ours: c.work === null ? null : c.work.toString("base64")
  }));
}
function journalToCarried(ctx, j) {
  return j.files.map((f) => ({
    repoRel: f.repoRel,
    abs: path2.join(ctx.repoRoot, f.repoRel),
    cls: f.cls,
    action: f.action,
    work: f.ours === null ? null : Buffer.from(f.ours, "base64"),
    oldHead: f.base === null ? null : Buffer.from(f.base, "base64"),
    liveWork: null
  }));
}
function restoreCarried(carried) {
  for (const c of carried) {
    if (c.liveWork === null) {
      if (fs.existsSync(c.abs)) {
        fs.rmSync(c.abs);
      }
    } else {
      fs.mkdirSync(path2.dirname(c.abs), { recursive: true });
      fs.writeFileSync(c.abs, c.liveWork);
    }
  }
}
function toB64(b) {
  return b === null ? null : b.toString("base64");
}
function reapplyCarried(ctx, carried) {
  const conflicts = [];
  const markerWrites = [];
  const now = (/* @__PURE__ */ new Date()).toISOString();
  for (const c of carried) {
    const newHead = readHeadWorktreeForm(ctx.repoRoot, c.repoRel);
    const base = c.oldHead;
    const ours = c.work;
    const theirs = newHead;
    const outcome = mergeTips(ctx.repoRoot, { base, ours, theirs });
    if (outcome.kind === "clean-delete") {
      if (fs.existsSync(c.abs)) {
        fs.rmSync(c.abs);
      }
      continue;
    }
    if (outcome.kind === "clean-write") {
      fs.mkdirSync(path2.dirname(c.abs), { recursive: true });
      fs.writeFileSync(c.abs, outcome.bytes);
      continue;
    }
    markerWrites.push({ abs: c.abs, bytes: outcome.markerBytes });
    conflicts.push({
      path: c.repoRel,
      cls: c.cls,
      base: toB64(base),
      ours: toB64(ours),
      theirs: toB64(theirs),
      materialized: outcome.markerBytes.toString("base64"),
      viewFlushed: false,
      createdAt: now
    });
  }
  return { conflicts, markerWrites };
}
function writeMarkers(markerWrites) {
  for (const m of markerWrites) {
    fs.mkdirSync(path2.dirname(m.abs), { recursive: true });
    fs.writeFileSync(m.abs, m.bytes);
  }
}
async function recoverCarryJournal(ctx) {
  if (!carryJournalExists(ctx.workspaceDir, ctx.wtName)) {
    return false;
  }
  return withLock(ctx.workspaceDir, async () => {
    const journal = readCarryJournal(ctx.workspaceDir, ctx.wtName);
    if (!journal) {
      return false;
    }
    pal.merge.rebaseAbort(ctx.repoRoot);
    const carried = journalToCarried(ctx, journal);
    const { conflicts, markerWrites } = reapplyCarried(ctx, carried);
    writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 1, conflicts });
    writeMarkers(markerWrites);
    if (conflicts.length > 0) {
      writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
        version: 1,
        conflicts: conflicts.map((c) => ({ ...c, viewFlushed: true }))
      });
    }
    deleteCarryJournal(ctx.workspaceDir, ctx.wtName);
    return true;
  });
}
async function streamReconcile(ctx, opts, stream) {
  const state = readStreams(ctx.workspaceDir);
  const defaultBranch = state.defaultBranch ?? "main";
  const remote = opts.remote ?? "origin";
  if (!opts.preview) {
    if (await recoverCarryJournal(ctx)) {
      await autoDiscoverPending(ctx.workspaceDir, ctx.wtName, ctx.repoRoot);
    }
    healCarriedConflicts(ctx);
  }
  if (opts.publish) {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label} cannot publish stream ${stream} yet (stream publishing is detached-HEAD state).`,
      hint: "Use 'sd pull' to rebase the stream onto the latest base, or check out a branch before running 'sd sync'."
    });
  }
  const remoteApplies = hasConfiguredOrigin(ctx, remote);
  const localDefault = revParse(`refs/heads/${defaultBranch}`, ctx.repoRoot);
  let defaultTip = localDefault;
  if (remoteApplies) {
    const fr = fetchUpstream(remote, defaultBranch, ctx.repoRoot);
    if (fr.kind === "fatal") {
      throw new SodaError({
        sdMessage: `soda: sd ${opts.label}: git fetch ${opts.remote} ${defaultBranch} failed: ${fr.stderr.trim()}`,
        hint: "Check the remote name and network connectivity."
      });
    }
    if (fr.kind === "ok" && fr.tip && localDefault && fr.tip !== localDefault && pal.history.isAncestor(localDefault, fr.tip, ctx.repoRoot)) {
      defaultTip = fr.tip;
    }
  }
  const streamTip = revParse("HEAD", ctx.repoRoot);
  if (!defaultTip || !streamTip) {
    return streamRebasedRecord(opts.label, stream, defaultBranch, streamTip, 0, true);
  }
  const oldBase = mergeBaseOf(ctx.repoRoot, defaultTip, streamTip);
  if (!oldBase || oldBase === defaultTip) {
    const ahead = revListCount(defaultTip, streamTip, ctx.repoRoot);
    return streamRebasedRecord(opts.label, stream, defaultBranch, streamTip, ahead, true);
  }
  if (opts.preview) {
    const behind = revListCount(streamTip, defaultTip, ctx.repoRoot);
    const ahead = revListCount(oldBase, streamTip, ctx.repoRoot);
    const rs = new ResultSet(opts.label);
    rs.addRecord(
      [
        { tag: "status", value: "preview" },
        { tag: "stream", value: stream },
        { tag: "onto", value: defaultBranch },
        { tag: "behind", value: behind },
        { tag: "ahead", value: ahead }
      ],
      `would rebase stream ${stream} (${ahead} commit(s)) onto ${defaultBranch} (${behind} new commit(s)).`
    );
    return rs;
  }
  const opened = openedEntries(ctx);
  if (defaultTip !== localDefault) {
    pal.refs.updateRef(`refs/heads/${defaultBranch}`, defaultTip, ctx.repoRoot);
  }
  return withLock(ctx.workspaceDir, async () => {
    const priorConflicts = new Map(
      readConflicts(ctx.workspaceDir, ctx.wtName).conflicts.map((c) => [c.path, c])
    );
    const carried = captureCarried(ctx, opened, priorConflicts);
    writeCarryJournal(ctx.workspaceDir, ctx.wtName, carryToJournalFiles(carried));
    cleanCarried(ctx, carried);
    const rb = pal.merge.rebaseOnto(defaultTip, oldBase, "HEAD", ctx.repoRoot);
    if (rb.status !== 0) {
      const unmerged = pal.diff.unmergedNames(ctx.repoRoot);
      const conflictPaths = unmerged.stdout.split("\n").map((p) => p.trim()).filter((p) => p.length > 0);
      pal.merge.rebaseAbort(ctx.repoRoot);
      restoreCarried(carried);
      deleteCarryJournal(ctx.workspaceDir, ctx.wtName);
      return { conflictPaths };
    }
    const newTip = revParse("HEAD", ctx.repoRoot);
    if (newTip) {
      pal.refs.updateRef(`refs/sd/streams/${stream}`, newTip, ctx.repoRoot);
    }
    const { conflicts: carryConflicts, markerWrites } = reapplyCarried(ctx, carried);
    writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 1, conflicts: carryConflicts });
    deleteCarryJournal(ctx.workspaceDir, ctx.wtName);
    await awaitConflictBarrier(ctx.workspaceDir);
    writeMarkers(markerWrites);
    if (carryConflicts.length > 0) {
      writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
        version: 1,
        conflicts: carryConflicts.map((c) => ({ ...c, viewFlushed: true }))
      });
    }
    return { newTip, carryConflicts };
  }).then(async (outcome) => {
    if ("conflictPaths" in outcome) {
      await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
        s.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
      });
      return streamConflictRecord(opts.label, stream, defaultBranch, outcome.conflictPaths);
    }
    const newTip = outcome.newTip;
    await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.streams[stream]) {
        s.streams[stream].tip = newTip ?? void 0;
      }
    });
    await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
      s.lastKnownHEAD = newTip;
      s.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
    });
    const ahead = newTip ? revListCount(defaultTip, newTip, ctx.repoRoot) : 0;
    if (outcome.carryConflicts.length > 0) {
      const paths = outcome.carryConflicts.map((c) => c.path);
      return streamCarriedConflictRecord(opts.label, stream, defaultBranch, newTip, ahead, paths);
    }
    return streamRebasedRecord(opts.label, stream, defaultBranch, newTip, ahead, false);
  });
}
function streamConflictRecord(label, stream, onto, paths) {
  const rs = new ResultSet(label);
  rs.addRecord(
    [
      { tag: "kind", value: "status" },
      { tag: "status", value: "conflicted" },
      { tag: "stream", value: stream },
      { tag: "onto", value: onto },
      { tag: "conflicts", value: paths.length }
    ],
    `Rebasing stream ${stream} onto ${onto} conflicts in ${paths.length} file(s); stream left untouched.`
  );
  for (const p of paths) {
    rs.addRecord(
      [
        { tag: "kind", value: "conflict" },
        { tag: "path", value: p }
      ],
      `  conflict: ${p}`
    );
  }
  return rs;
}
function streamRebasedRecord(label, stream, onto, tip, ahead, noop) {
  const rs = new ResultSet(label);
  rs.addRecord(
    [
      { tag: "status", value: noop ? "up-to-date" : "rebased" },
      { tag: "stream", value: stream },
      { tag: "onto", value: onto },
      { tag: "commit", value: tip ?? "" },
      { tag: "ahead", value: ahead }
    ],
    noop ? `Stream ${stream} is up to date with ${onto}.` : `Rebased stream ${stream} onto ${onto} at ${tip}.`
  );
  return rs;
}
function streamCarriedConflictRecord(label, stream, onto, tip, ahead, paths) {
  const rs = new ResultSet(label);
  rs.addRecord(
    [
      { tag: "kind", value: "status" },
      { tag: "status", value: "conflicted" },
      { tag: "stream", value: stream },
      { tag: "onto", value: onto },
      { tag: "commit", value: tip ?? "" },
      { tag: "ahead", value: ahead },
      { tag: "conflicts", value: paths.length }
    ],
    `Rebased stream ${stream} onto ${onto} at ${tip}; ${paths.length} carried edit(s) conflicted and were left as worktree markers to resolve.`
  );
  for (const p of paths) {
    rs.addRecord(
      [
        { tag: "kind", value: "conflict" },
        { tag: "path", value: p }
      ],
      `  conflict: ${p}`
    );
  }
  return rs;
}
function mergeBaseOf(repoRoot, a, b) {
  const r = pal.history.mergeBase(a, b, repoRoot);
  if (r.status !== 0) {
    return null;
  }
  return r.stdout.trim() || null;
}
function previewReconcile(ctx, opts, branch, remote, localRef = "HEAD", stream) {
  const upstreamLabel = `${remote}/${branch}`;
  const fr = fetchUpstream(remote, branch, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label}: git fetch ${remote} ${branch} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity."
    });
  }
  const ours = revParse(localRef, ctx.repoRoot);
  if (!ours) {
    throw new SodaError({ sdMessage: `soda: sd ${opts.label}: local branch ${branch} has no commits.` });
  }
  if (fr.kind === "missing") {
    const ahead2 = countCommits(localRef, ctx.repoRoot);
    return previewRecord(
      opts,
      branch,
      upstreamLabel,
      0,
      ahead2,
      missingUpstreamText(opts, branch, upstreamLabel, ahead2),
      stream
    );
  }
  const theirs = fr.tip;
  if (!theirs || theirs === ours) {
    return upToDate(opts.label, branch, upstreamLabel, stream);
  }
  const behind = revListCount(ours, theirs, ctx.repoRoot);
  const ahead = revListCount(theirs, ours, ctx.repoRoot);
  const parts = [];
  if (behind > 0) {
    parts.push(`would pull ${behind} commit(s) from ${upstreamLabel}`);
  }
  if (ahead > 0 && opts.publish) {
    parts.push(`would push ${ahead} commit(s) to ${upstreamLabel}`);
  } else if (ahead > 0) {
    parts.push(`${ahead} local commit(s) ahead of ${upstreamLabel}`);
  }
  const text = parts.length > 0 ? parts.join("; ") + "." : `${branch} is up to date with ${upstreamLabel}.`;
  return previewRecord(opts, branch, upstreamLabel, behind, ahead, text, stream);
}
function previewRecord(opts, branch, upstreamLabel, behind, ahead, text, stream) {
  const rs = new ResultSet(opts.label);
  rs.addRecord(
    [
      { tag: "status", value: "preview" },
      ...stream ? [{ tag: "stream", value: stream }] : [],
      { tag: "branch", value: branch },
      { tag: "upstream", value: upstreamLabel },
      { tag: "behind", value: behind },
      { tag: "ahead", value: ahead }
    ],
    text
  );
  return rs;
}
function missingUpstreamText(opts, branch, upstreamLabel, ahead) {
  if (opts.publish) {
    return `would publish ${branch} to ${upstreamLabel} (upstream branch does not exist yet).`;
  }
  return `${ahead} local commit(s) ahead of ${upstreamLabel} (upstream branch does not exist yet).`;
}
function runFetchOnly(ctx, opts, head, stream) {
  let remote;
  let target;
  if (head.ref) {
    const branch = head.ref.replace(/^refs\/heads\//, "");
    ({ remote, target } = resolveDefaultStreamBinding(ctx, stream, opts, branch));
  } else {
    const binding = readStreams(ctx.workspaceDir).streams[stream];
    target = opts.streamBranch ?? binding?.remoteBranch ?? DEFAULT_STREAM;
    remote = opts.remoteExplicit && opts.remote ? opts.remote : binding?.remote ?? "origin";
  }
  const upstream = `${remote}/${target}`;
  if (!hasConfiguredOrigin(ctx, remote)) {
    const rs2 = new ResultSet(opts.label);
    rs2.addRecord(
      [
        { tag: "status", value: "up-to-date" },
        { tag: "remote", value: remote },
        { tag: "upstream", value: upstream },
        { tag: "behind", value: 0 },
        { tag: "worktreeUpdated", value: false },
        { tag: "published", value: false }
      ],
      `No remote '${remote}' is configured; nothing to fetch.`
    );
    return rs2;
  }
  const fr = fetchUpstream(remote, target, ctx.repoRoot);
  if (fr.kind === "fatal") {
    throw new SodaError({
      sdMessage: `soda: sd ${opts.label} -e: git fetch ${remote} ${target} failed: ${fr.stderr.trim()}`,
      hint: "Check the remote name and network connectivity."
    });
  }
  const tip = fr.kind === "ok" ? fr.tip : null;
  const ours = revParse("HEAD", ctx.repoRoot);
  const behind = tip && ours ? revListCount(ours, tip, ctx.repoRoot) : 0;
  const rs = new ResultSet(opts.label);
  const fields = [
    { tag: "status", value: tip ? "fetched" : "up-to-date" },
    { tag: "remote", value: remote },
    { tag: "upstream", value: upstream },
    { tag: "fetched", value: tip },
    { tag: "behind", value: behind },
    { tag: "worktreeUpdated", value: false },
    { tag: "published", value: false }
  ];
  const text = tip ? behind > 0 ? `Fetched ${upstream} at ${tip}. ${target} is ${behind} commit(s) behind. Run sd pull to integrate.` : `Fetched ${upstream} at ${tip}. ${target} is up to date.` : `Fetched ${upstream}; the remote branch does not exist yet.`;
  rs.addRecord(fields, text);
  return rs;
}
function upToDate(label, branch, upstreamLabel, stream) {
  const rs = new ResultSet(label);
  rs.addRecord(
    [
      { tag: "status", value: "up-to-date" },
      ...stream ? [{ tag: "stream", value: stream }] : [],
      { tag: "branch", value: branch },
      { tag: "upstream", value: upstreamLabel }
    ],
    `${branch} is up to date with ${upstreamLabel}.`
  );
  return rs;
}
function mapReconcileError(err, label) {
  if (!(err instanceof ReconcileError)) {
    return err instanceof Error ? err : new Error(String(err));
  }
  switch (err.code) {
    case "conflict": {
      const list = err.paths.map((p) => `
	${p} - changed on both sides`).join("");
      return new SodaError({
        sdMessage: `soda: cannot ${label}; ${err.paths.length} path(s) conflict.${list}`,
        hint: "Reconcile these files by hand, commit, then run sd " + label + " again."
      });
    }
    case "worktree-blocked":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "Commit or revert your local changes, or pass -f to discard them."
      });
    case "fetch-failed":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "Check the remote name and network connectivity."
      });
    case "push-failed":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "Check push permissions for the remote."
      });
    case "unrelated-histories":
      return new SodaError({ sdMessage: `soda: ${err.message}` });
    case "no-upstream":
      return new SodaError({ sdMessage: `soda: ${err.message}` });
    case "exhausted":
      return new SodaError({
        sdMessage: `soda: ${err.message}`,
        hint: "The upstream is changing rapidly. Run sd " + label + " again."
      });
    default:
      return new SodaError({ sdMessage: `soda: ${err.message}` });
  }
}
function buildResult(r, label, publish, stream) {
  const rs = new ResultSet(label);
  const combined = r.oursOnlyPaths.length + r.theirsOnlyPaths.length;
  const fields = [
    { tag: "status", value: r.status },
    ...stream ? [{ tag: "stream", value: stream }] : [],
    { tag: "branch", value: r.branch },
    { tag: "remote", value: r.remote },
    { tag: "upstream", value: r.upstreamLabel },
    { tag: "commit", value: r.newSha },
    // `pushed` only makes sense on the publishing path. sd pull never pushes,
    // so emitting an always-false field there is just noise.
    ...publish ? [{ tag: "pushed", value: r.pushed }] : [],
    { tag: "worktree", value: r.worktreeUpdated },
    { tag: "attempts", value: r.attempts },
    { tag: "unioned", value: r.unionedPaths.length },
    { tag: "combined", value: combined }
  ];
  rs.addRecord(fields, renderText(r, combined));
  return rs;
}
function renderText(r, combined) {
  switch (r.status) {
    case "up-to-date":
      return `${r.branch} is up to date with ${r.upstreamLabel}.`;
    case "fast-forward":
      return `Fast-forwarded ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.`;
    case "ahead":
      return `${r.branch} is ahead of ${r.upstreamLabel}. Run sd push (or sd sync) to publish.`;
    case "published":
      return `Published ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.`;
    case "already-ahead":
      return `Pushed ${r.branch} to ${r.upstreamLabel} at ${r.newSha}.`;
    case "reconciled": {
      const tail = r.pushed ? `${r.branch} now at ${r.newSha} (pushed).` : `${r.branch} now at ${r.newSha} (local). Run sd push to publish.`;
      return `Reconciled ${r.branch} with ${r.upstreamLabel}.
Unioned ${r.unionedPaths.length} file(s); combined ${combined} file(s) in ${r.attempts} attempt(s).
` + tail;
    }
    default:
      return `${r.branch}: ${r.status}.`;
  }
}

export {
  lifecycleHooksEnabled,
  runLifecycleHook,
  shouldIncludeLifecycleHookEnvelope,
  buildLifecycleEnvelopeFromBase,
  runReconcile,
  previewDefaultStreamRepair,
  executeDefaultStreamRepair,
  foldFootprint,
  recordMerge
};
