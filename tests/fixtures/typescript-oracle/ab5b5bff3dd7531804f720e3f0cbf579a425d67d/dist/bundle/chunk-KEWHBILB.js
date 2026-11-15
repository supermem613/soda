import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  createProgressRenderer
} from "./chunk-GYBH2HJU.js";
import {
  nextCl
} from "./chunk-PGKDNGCN.js";
import {
  expandPathArgs
} from "./chunk-S4HSREWN.js";
import {
  assertNoStagedIndexChange
} from "./chunk-B5K2X74M.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  ConfigResolver,
  depotToRepoRel,
  detectFileType,
  guardedMutation,
  resolveFileArg,
  runCommand,
  toDepotPath
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  DEFAULT_STREAM,
  caseCollidingEntries,
  currentStream,
  dirtyCollisionVariant,
  dropAssignments,
  ensureChangelist,
  fileHasVisibleChunksForChangelist,
  findOpenedFile,
  lookupBlobAt,
  lookupBlobsAtBatch,
  materializeExcludingOwnership,
  mutatePending,
  mutateState,
  mutateStreams,
  normalizePath,
  pal,
  pruneEmptyNamedChangelists,
  readHeadBlobAsync,
  readHeadWorktreeForm,
  readPending,
  readStreams,
  resolveCommit,
  resolveHaveBlob,
  treeDroppingIndexEntry,
  updateRefCas,
  validateBlobObjectsBatch,
  worktreeFormAsync,
  worktreeFormAsyncValidatedBlob,
  writeWorktreeBytes,
  writeWorktreeFiltered
} from "./chunk-EV4QPXXP.js";
import {
  findRepoRoot,
  getActivePerf,
  readHeadDirect,
  repoWorkspaceDir,
  worktreeName
} from "./chunk-5OFI3CXK.js";
import {
  SodaError,
  fileNotOpened
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  StructuredResult
} from "./chunk-RV4J47W2.js";

// src/commands/revert.ts
import path2 from "node:path";

// src/commands/revertChange.ts
import path from "node:path";
async function revertSubmittedChange(ctx, change, cmdOpts, verb = "undo") {
  if (!change) {
    throw new SodaError({
      sdMessage: `Usage: sd ${verb} <change> [-f]`,
      hint: verb === "undo" ? "Pass the changelist number to undo." : "Pass the submitted change or commit to revert."
    });
  }
  const pendingForArg = readPending(ctx.workspaceDir, ctx.wtName);
  if (pendingForArg.changelists[change]) {
    throw new SodaError({
      sdMessage: `soda: change ${change} is pending, not submitted.`,
      hint: `Use 'sd revert -c ${change}' to discard pending changes.`
    });
  }
  const sha = resolveCommit(change, ctx.repoRoot);
  if (!sha) {
    throw new SodaError({ sdMessage: `Change ${change} unknown.` });
  }
  const typeCheck = pal.commit.catFileType(sha, ctx.repoRoot);
  if (typeCheck.status !== 0 || typeCheck.stdout.trim() !== "commit") {
    throw new SodaError({
      sdMessage: `soda: change ${change} points at missing or non-commit object ${sha}.`,
      hint: "Repo history may have been rewritten or pruned."
    });
  }
  const parents = pal.commit.revListParents(sha, ctx.repoRoot);
  if (parents.status !== 0) {
    throw new Error(`rev-list --parents failed: ${parents.stderr}`);
  }
  const parentShas = parents.stdout.trim().split(/\s+/).slice(1);
  if (parentShas.length === 0) {
    throw new SodaError({ sdMessage: `soda: cannot ${verb} initial commit ${change} (no parent).` });
  }
  if (parentShas.length > 1) {
    throw new SodaError({
      sdMessage: `soda: cannot ${verb} merge commit ${change} (has ${parentShas.length} parents).`
    });
  }
  const parent = parentShas[0];
  const diff = pal.diff.nameStatusZ(`${parent}..${sha}`, ctx.repoRoot);
  if (diff.status !== 0) {
    throw new Error(`git diff failed: ${diff.stderr}`);
  }
  const entries = parseDiffNameStatusZ(diff.stdout);
  if (entries.length === 0) {
    throw new SodaError({ sdMessage: `soda: change ${change} has no files to ${verb}.` });
  }
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const headSha = pal.history.revParse("HEAD", ctx.repoRoot);
  const inverses = [];
  for (const e of entries) {
    const rel = e.path;
    const abs = path.resolve(ctx.repoRoot, rel);
    const depot = toDepotPath(abs, ctx);
    const existing = findOpenedFile(pending, abs);
    if (existing) {
      throw new SodaError({
        sdMessage: `${depot} - already opened for ${existing.file.action} in change ${existing.cl}.`,
        hint: `'sd revert ${rel}' first, then retry sd ${verb}.`
      });
    }
    const targetBlob = lookupBlobAt(sha, rel, ctx.repoRoot);
    const parentBlob = lookupBlobAt(parent, rel, ctx.repoRoot);
    const headBlob = headSha ? lookupBlobAt(headSha, rel, ctx.repoRoot) : null;
    assertNoStagedIndexChange(depot, rel, ctx.repoRoot);
    if (!cmdOpts.f && headBlob !== targetBlob) {
      throw new SodaError({
        sdMessage: `${depot} - has been modified since change ${change}.`,
        hint: `Use 'sd ${verb} -f' to overwrite later changes with the pre-${change} contents.`
      });
    }
    if (e.status === "A") {
      inverses.push({
        rel,
        workspacePath: abs,
        depotPath: depot,
        inverse: "delete",
        newContent: null,
        currentBlob: headBlob
      });
      continue;
    }
    if (e.status === "D") {
      if (!parentBlob) {
        throw new Error(`internal: parent blob missing for D entry ${rel}`);
      }
      if (fs.existsSync(abs)) {
        throw new SodaError({
          sdMessage: `${depot} - path already exists in working tree; would overwrite untracked file.`,
          hint: `Remove '${rel}' first or move it aside.`
        });
      }
      const cat = pal.objects.showBlob(`${parent}:${rel}`, ctx.repoRoot);
      if (cat.status !== 0) {
        throw new Error(`cat-file ${parent}:${rel}: ${cat.stderr}`);
      }
      inverses.push({
        rel,
        workspacePath: abs,
        depotPath: depot,
        inverse: "add",
        newContent: cat.stdout,
        currentBlob: null
      });
      continue;
    }
    if (!parentBlob) {
      throw new Error(`internal: parent blob missing for M entry ${rel}`);
    }
    const catM = pal.objects.showBlob(`${parent}:${rel}`, ctx.repoRoot);
    if (catM.status !== 0) {
      throw new Error(`cat-file ${parent}:${rel}: ${catM.stderr}`);
    }
    inverses.push({
      rel,
      workspacePath: abs,
      depotPath: depot,
      inverse: "edit",
      newContent: catM.stdout,
      currentBlob: headBlob
    });
  }
  for (const inverse of inverses) {
    ctx.globals.undoWorktreeRecorder?.record(inverse.rel);
  }
  const newCl = await nextCl(ctx.workspaceDir, ctx.meta.clonePrefix);
  const backups = [];
  try {
    for (const inv of inverses) {
      const existed = fs.existsSync(inv.workspacePath);
      const bytes = existed ? fs.readFileSync(inv.workspacePath) : void 0;
      backups.push({ abs: inv.workspacePath, existed, bytes });
      if (inv.inverse === "delete") {
        if (existed) {
          fs.rmSync(inv.workspacePath, { force: true });
        }
      } else {
        writeWorktreeFiltered(ctx.repoRoot, inv.rel, { bytes: inv.newContent ?? Buffer.alloc(0) });
      }
    }
  } catch (err) {
    for (const b of backups) {
      try {
        if (b.existed && b.bytes !== void 0) {
          fs.writeFileSync(b.abs, b.bytes);
        } else if (!b.existed && fs.existsSync(b.abs)) {
          fs.rmSync(b.abs, { force: true });
        }
      } catch {
      }
    }
    throw new SodaError({
      sdMessage: `soda: ${verb} failed mid-apply: ${/* SAFETY: asserted as Error. */
      err.message}. Working tree rolled back.`
    });
  }
  const now = (/* @__PURE__ */ new Date()).toISOString();
  const description = `${verb === "undo" ? "Undo" : "Revert"} of change ${sha}.`;
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const ch = ensureChangelist(state, newCl);
    ch.description = description;
    for (const inv of inverses) {
      ch.files.push({
        workspacePath: inv.workspacePath,
        depotPath: inv.depotPath,
        action: inv.inverse,
        type: detectFileType(inv.workspacePath),
        haveRev: inv.currentBlob ?? "0",
        openedAt: now
      });
    }
    ch.updatedAt = now;
  });
  return new StructuredResult(verb, [
    {
      cl: newCl,
      ...verb === "undo" ? { undoOf: sha } : { revertOf: sha },
      paths: inverses.map((inv) => depotToRepoRel(inv.depotPath))
    }
  ]);
}
function parseDiffNameStatusZ(out) {
  const entries = [];
  const parts = out.split("\0");
  for (let i = 0; i < parts.length - 1; ) {
    const status = parts[i];
    if (!status) {
      i += 1;
      continue;
    }
    const path3 = parts[i + 1];
    if (path3 && (status === "A" || status === "D" || status === "M")) {
      entries.push({ status, path: path3 });
    }
    i += 2;
  }
  return entries;
}

// src/commands/revert.ts
var REVERT_PROGRESS_INTERVAL_MS = 3e4;
var COLLISION_PERF_PREFIX = "revert:collision:";
function withRevertPerfSpan(name, work) {
  const perf = getActivePerf();
  if (!perf) {
    return work();
  }
  perf.startSpan(name);
  try {
    const result = work();
    perf.endSpan(name, { outcome: "success" });
    return result;
  } catch (error) {
    perf.endSpan(name, { outcome: "error" });
    throw error;
  }
}
async function withRevertPerfSpanAsync(name, work) {
  const perf = getActivePerf();
  if (!perf) {
    return work();
  }
  perf.startSpan(name);
  try {
    const result = await work();
    perf.endSpan(name, { outcome: "success" });
    return result;
  } catch (error) {
    perf.endSpan(name, { outcome: "error" });
    throw error;
  }
}
function createRevertProgressReporter(options) {
  const now = options.now ?? (() => Date.now());
  let started = false;
  let current = 0;
  let total = 0;
  let lastEmittedAt = 0;
  function emit(message) {
    options.renderer.emit({
      command: "revert",
      phase: "restore",
      message,
      current,
      total,
      fraction: total === 0 ? 0 : current / total
    });
  }
  return {
    start(startTotal) {
      total = startTotal;
      current = 0;
      lastEmittedAt = now();
      started = true;
      emit("restore started");
    },
    pathCompleted(outcome) {
      if (!started) {
        throw new Error("revert progress must start before recording a path");
      }
      current += 1;
      if (now() - lastEmittedAt >= REVERT_PROGRESS_INTERVAL_MS) {
        lastEmittedAt = now();
        emit(`restore ${outcome}`);
      }
    },
    finish() {
      if (!started) {
        return;
      }
      emit(current === total ? "restore complete" : "restore incomplete");
      started = false;
    }
  };
}
function registerRevert(globals) {
  return async (filesOrArgs, cmdOpts) => {
    const files = Array.isArray(filesOrArgs) ? filesOrArgs : [filesOrArgs];
    const knownTargets = knownOpenedTargets(globals, files, cmdOpts);
    return runCommand(
      "revert",
      globals,
      async (ctx) => {
        const progressRenderer = createProgressRenderer({
          err: ctx.globals.host ? { write: (chunk) => ctx.globals.host.err(chunk) } : void 0,
          isTTY: process.stderr.isTTY === true,
          spinnerFrames: [""]
        });
        const progress = createRevertProgressReporter({ renderer: progressRenderer });
        try {
          const perf = ctx.globals.perf;
          if (!perf) {
            return dispatchRevert(ctx, files, cmdOpts, void 0, progress);
          }
          const phaseName = "revert:restore";
          perf.startSpan(phaseName);
          const stats = { attemptedPaths: 0, reverted: 0, warnings: 0, errors: 0 };
          try {
            const result = await dispatchRevert(ctx, files, cmdOpts, stats, progress);
            perf.endSpan(phaseName, { outcome: "success", ...stats });
            return result;
          } catch (error) {
            perf.endSpan(phaseName, { outcome: "error", ...stats });
            throw error;
          }
        } finally {
          progressRenderer.done();
        }
      },
      knownTargets === null ? {} : {
        knownOpenedTargets: {
          mode: "discovered-unknown-worktree-changes",
          staleOpenedMode: "scoped-known-opened-targets",
          targetCount: knownTargets.length
        },
        staleOpenedWorkspacePaths: knownTargets
      }
    );
  };
}
function knownOpenedTargets(globals, files, cmdOpts) {
  if (cmdOpts.a || files.length === 0) {
    return null;
  }
  try {
    const cwd = globals.workingDir ?? process.cwd();
    const repoRoot = findRepoRoot(cwd);
    const workspaceDir = repoWorkspaceDir(repoRoot);
    const wtName = worktreeName(repoRoot);
    const pending = readPending(workspaceDir, wtName);
    const targets = /* @__PURE__ */ new Map();
    for (const file of files) {
      if (file.includes("*") || file.includes("?") || file.endsWith("...")) {
        return null;
      }
      const abs = file.startsWith("//depot/") ? path2.resolve(repoRoot, depotToRepoRel(file)) : path2.resolve(cwd, file);
      const opened = findOpenedInCl(pending, abs, cmdOpts.c);
      if (!opened) {
        return null;
      }
      targets.set(normalizePath(opened.file.workspacePath), opened.file.workspacePath);
    }
    return [...targets.values()];
  } catch {
    return null;
  }
}
async function dispatchRevert(ctx, filesOrArgs, cmdOpts, perfStats, progress) {
  const files = Array.isArray(filesOrArgs) ? filesOrArgs : [filesOrArgs];
  if (cmdOpts.a || cmdOpts.c) {
    return revertOpenedFiles(ctx, files, cmdOpts, perfStats, progress);
  }
  if (files.length === 1) {
    const collisionResolve = maybeResolveCollision(ctx, files[0], cmdOpts);
    if (collisionResolve) {
      const result2 = await collisionResolve;
      recordRevertPerfResult(perfStats, result2);
      return result2;
    }
  }
  if (files.length === 1) {
    const target = files[0];
    const pending = readPending(ctx.workspaceDir, ctx.wtName);
    const opened = findOpenedFile(pending, resolveFileArg(target, ctx));
    const pendingCl = pending.changelists[target];
    const probeCommit = pendingCl !== void 0 || looksLikeCommitId(target);
    const resolvedCommit = probeCommit ? resolveCommit(target, ctx.repoRoot) : null;
    if ((resolvedCommit || pendingCl) && opened) {
      throw new SodaError({
        sdMessage: `soda: ambiguous revert target ${target}; it matches both an opened file and a change.`,
        hint: "Disambiguate by passing a file path or a commit/changelist ID."
      });
    }
    if (resolvedCommit || pendingCl) {
      const result2 = await guardedMutation(
        ctx.workspaceDir,
        ctx.wtName,
        "reverting",
        () => revertSubmittedChange(ctx, target, { f: false }, "revert")
      );
      recordRevertPerfResult(perfStats, result2);
      return result2;
    }
  }
  const result = await revertOpenedFiles(ctx, files, cmdOpts, perfStats, progress);
  recordRevertPerfResult(perfStats, result);
  return result;
}
function looksLikeCommitId(token) {
  if (token === "HEAD" || token === "FETCH_HEAD" || token === "ORIG_HEAD" || token === "MERGE_HEAD") {
    return true;
  }
  if (token.startsWith("refs/")) {
    return true;
  }
  if (/^[0-9a-f]{4,64}$/i.test(token)) {
    return true;
  }
  if (/[~^:@]/.test(token)) {
    return true;
  }
  return false;
}
function maybeResolveCollision(ctx, target, cmdOpts) {
  const collisions = withRevertPerfSpan(
    `${COLLISION_PERF_PREFIX}detection`,
    () => caseCollidingEntries(ctx.repoRoot)
  );
  if (collisions.length === 0) {
    return null;
  }
  let rel;
  try {
    rel = depotToRepoRel(toDepotPath(resolveFileArg(target, ctx), ctx));
  } catch {
    return null;
  }
  const match = collisions.find((c) => c.variants.some((v) => v.path === rel));
  if (!match) {
    return null;
  }
  const dropPath = withRevertPerfSpan(
    `${COLLISION_PERF_PREFIX}dirty-variant`,
    () => dirtyCollisionVariant(ctx.repoRoot, match)
  );
  if (!cmdOpts.f) {
    throw new SodaError({
      sdMessage: `soda: ${rel} is one side of a case-only collision that a case-insensitive filesystem cannot materialize; a plain revert cannot fix it.`,
      hint: `Resolve it with \`sd revert ${dropPath} -f\`, which commits the removal of the colliding index entry and rewrites HEAD.`
    });
  }
  return guardedMutation(ctx.workspaceDir, ctx.wtName, "reverting", () => resolveCaseCollision(ctx, dropPath));
}
async function resolveCaseCollision(ctx, dropPath) {
  const head = readHeadDirect(ctx.repoRoot);
  if (!head.sha) {
    throw new SodaError({ sdMessage: "soda: cannot resolve a case collision with no commits in the repository." });
  }
  const headSha = head.sha;
  const tree = withRevertPerfSpan(
    `${COLLISION_PERF_PREFIX}tree-build`,
    () => treeDroppingIndexEntry(ctx.repoRoot, headSha, dropPath)
  );
  const resolver = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
  const message = `sd revert -f: drop case-only index collision ${dropPath}`;
  const ct = withRevertPerfSpan(
    `${COLLISION_PERF_PREFIX}commit-tree`,
    () => pal.commit.commitTree(resolver.gitConfigArgs(), tree, message, [headSha], { cwd: ctx.repoRoot })
  );
  if (ct.status !== 0) {
    throw new Error(`commit-tree: ${ct.stderr}`);
  }
  const newSha = ct.stdout.trim();
  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === void 0) {
    streams = await withRevertPerfSpanAsync(
      `${COLLISION_PERF_PREFIX}state-update`,
      () => mutateStreams(ctx.workspaceDir, (state) => {
        if (state.current[ctx.wtName] === void 0) {
          state.current[ctx.wtName] = DEFAULT_STREAM;
        }
      })
    );
  }
  const stream = currentStream(streams, ctx.wtName);
  const onStream = stream !== DEFAULT_STREAM;
  if (!head.ref && !onStream) {
    throw new SodaError({
      sdMessage: "soda: cannot resolve a case collision on detached HEAD.",
      hint: "Check out a branch with 'git switch <branch>' first, or 'sd stream switch <name>'."
    });
  }
  const targetRef = onStream ? `refs/sd/streams/${stream}` : head.ref;
  const targetLabel = onStream ? `stream ${stream}` : targetRef.replace(/^refs\/heads\//, "");
  withRevertPerfSpan(`${COLLISION_PERF_PREFIX}ref-update`, () => {
    const curHeadOnRef = pal.history.revParse(targetRef, ctx.repoRoot);
    if (curHeadOnRef !== headSha) {
      throw new SodaError({
        sdMessage: `soda: ${targetLabel} moved during revert (now ${curHeadOnRef}; was ${headSha}). Sync and try again.`
      });
    }
    updateRefCas(targetRef, newSha, headSha, ctx.repoRoot);
    if (onStream) {
      const mv = pal.refs.updateRefNoDeref("HEAD", newSha, ctx.repoRoot);
      if (mv.status !== 0) {
        throw new Error(`failed to advance detached HEAD: ${mv.stderr}`);
      }
    }
  });
  await withRevertPerfSpanAsync(`${COLLISION_PERF_PREFIX}state-update`, async () => {
    await mutateState(ctx.workspaceDir, ctx.wtName, (state) => {
      state.lastKnownHEAD = newSha;
      state.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
    });
    if (onStream) {
      await mutateStreams(ctx.workspaceDir, (state) => {
        if (state.streams[stream]) {
          state.streams[stream].tip = newSha;
        }
      });
    }
  });
  withRevertPerfSpan(`${COLLISION_PERF_PREFIX}index-resync`, () => {
    const indexResync = pal.index.updateIndexForceRemovePathspec(dropPath, { cwd: ctx.repoRoot });
    if (indexResync.status !== 0) {
      throw new Error(`git update-index --force-remove -- ${dropPath} failed: ${indexResync.stderr.trim()}`);
    }
  });
  const rs = new ResultSet("revert");
  rs.addRecord(
    [
      { tag: "path", value: dropPath },
      { tag: "action", value: "resolved" },
      { tag: "commit", value: newSha }
    ],
    `${dropPath} - resolved case-only collision; HEAD rewritten to ${newSha}`
  );
  return rs;
}
async function revertOpenedFiles(ctx, files, cmdOpts, perfStats, progress) {
  try {
    return await guardedMutation(
      ctx.workspaceDir,
      ctx.wtName,
      "reverting",
      () => revertOpenedFilesInner(ctx, files, cmdOpts, perfStats, progress)
    );
  } finally {
    progress?.finish();
  }
}
async function revertOpenedFilesInner(ctx, files, cmdOpts, perfStats, progress) {
  const filterCl = cmdOpts.c;
  const all = !!cmdOpts.a;
  if (!all && files.length === 0) {
    throw new SodaError({ sdMessage: "Usage: revert [-a] [-c changelist#] files..." });
  }
  if (all && files.length > 0) {
    throw new SodaError({ sdMessage: "Usage: -a and file arguments are mutually exclusive." });
  }
  const rs = new ResultSet("revert");
  const restoreErrors = [];
  await mutatePending(ctx.workspaceDir, ctx.wtName, async (state) => {
    const targets = [];
    if (all) {
      for (const [cl, ch] of Object.entries(state.changelists)) {
        if (filterCl && cl !== filterCl) {
          continue;
        }
        for (const f of ch.files) {
          targets.push({ cl, file: f });
        }
      }
    } else {
      const opened = [];
      for (const [cl, ch] of Object.entries(state.changelists)) {
        if (filterCl && cl !== filterCl) {
          continue;
        }
        for (const f of ch.files) {
          opened.push({ rel: depotToRepoRel(f.depotPath), abs: f.workspacePath });
        }
      }
      const { expanded, unmatched } = expandPathArgs(files, opened, ctx.globals.workingDir ?? process.cwd());
      if (unmatched.length > 0) {
        throw new SodaError({ sdMessage: `soda: no opened files match ${unmatched.join(", ")}` });
      }
      const seen = /* @__PURE__ */ new Set();
      for (const arg of expanded) {
        const abs = resolveFileArg(arg, ctx);
        const key = normalizePath(abs);
        if (seen.has(key)) {
          continue;
        }
        seen.add(key);
        const opened2 = findOpenedInCl(state, abs, filterCl);
        if (!opened2) {
          throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
        }
        if (filterCl && opened2.cl !== filterCl) {
          throw new SodaError({
            sdMessage: `${toDepotPath(abs, ctx)} - is opened in change ${opened2.cl}, not ${filterCl}.`
          });
        }
        targets.push(opened2);
      }
    }
    const removeFromPending = /* @__PURE__ */ new Set();
    const warnings = [];
    const successes = [];
    for (const target of targets) {
      const rel = path2.relative(ctx.repoRoot, target.file.workspacePath).split(path2.sep).join("/");
      ctx.globals.undoWorktreeRecorder?.record(rel);
    }
    if (perfStats) {
      perfStats.attemptedPaths = targets.length;
    }
    const activeProgress = progress && targets.length > 1 ? progress : void 0;
    activeProgress?.start(targets.length);
    const headShaByRel = lookupBlobsAtBatch(
      "HEAD",
      targets.map((t) => path2.relative(ctx.repoRoot, t.file.workspacePath).split(path2.sep).join("/")),
      ctx.repoRoot
    );
    const knownBlobIds = new Set(
      [...headShaByRel.values()].filter((blobSha) => blobSha !== null)
    );
    const restorePlanByTarget = prepareRestoreBlobPlan(targets, state, ctx.repoRoot, knownBlobIds);
    for (const t of targets) {
      const assigns = state.chunkOwnership?.[t.file.depotPath] ?? [];
      const hasChunkAssignments = assigns.length > 0;
      const visibleToCl = hasChunkAssignments && fileHasVisibleChunksForChangelist(state, ctx.repoRoot, t.cl, t.file);
      const outcome = await (t.file.action === "edit" && t.file.type === "text" && hasChunkAssignments ? visibleToCl ? applyChunkRestore(t.file, t.cl, state, ctx.repoRoot) : applyChunkRestore(t.file, t.cl, state, ctx.repoRoot, t.cl) : applyRestore(t.file, ctx.repoRoot, headShaByRel, restorePlanByTarget.get(restoreTargetKey(t.cl, t.file))));
      if (outcome.removeFromPending) {
        removeFromPending.add(`${t.cl}::${normalizePath(t.file.workspacePath)}`);
        successes.push(t);
        if (perfStats) {
          perfStats.reverted += 1;
        }
      }
      if (outcome.warning) {
        warnings.push(`${t.file.depotPath}: ${outcome.warning}`);
        if (perfStats) {
          perfStats.warnings += 1;
        }
      }
      if (outcome.error) {
        restoreErrors.push(`${t.file.depotPath}: ${outcome.error}`);
        if (perfStats) {
          perfStats.errors += 1;
        }
      }
      if (outcome.staleHead) {
        warnings.push(`${t.file.depotPath}: restored content differs from HEAD; file may be assigned by auto-discovery`);
        if (perfStats) {
          perfStats.warnings += 1;
        }
      }
      activeProgress?.pathCompleted(
        outcome.error ? "error" : outcome.warning || outcome.staleHead ? "warning" : "success"
      );
    }
    for (const [cl, ch] of Object.entries(state.changelists)) {
      const kept = ch.files.filter(
        (f) => !removeFromPending.has(`${cl}::${normalizePath(f.workspacePath)}`)
      );
      if (kept.length !== ch.files.length) {
        ch.files = kept;
        ch.updatedAt = (/* @__PURE__ */ new Date()).toISOString();
      }
    }
    for (const t of successes) {
      dropAssignments(state.chunkOwnership, t.file.depotPath, t.cl);
    }
    pruneEmptyNamedChangelists(state);
    if (!state.changelists[DEFAULT_CL]) {
      const now = (/* @__PURE__ */ new Date()).toISOString();
      state.changelists[DEFAULT_CL] = {
        description: "",
        files: [],
        createdAt: now,
        updatedAt: now
      };
    }
    for (const t of successes) {
      rs.addRecord(
        [
          { tag: "path", value: depotToRepoRel(t.file.depotPath) },
          { tag: "action", value: "reverted" },
          { tag: "cl", value: t.cl },
          { tag: "was", value: t.file.action }
        ],
        `${t.file.depotPath}#${t.file.haveRev === "0" ? "none" : "have"} - was ${t.file.action}, reverted`
      );
    }
    for (const w of warnings) {
      rs.addRecord([{ tag: "warning", value: w }], `warning: ${w}`);
    }
    for (const entry of restoreErrors) {
      rs.addRecord([{ tag: "error", value: entry }], `error: ${entry}`);
    }
  });
  if (restoreErrors.length > 0) {
    throw new SodaError({
      sdMessage: `soda: revert could not restore ${restoreErrors.length} path(s): ${restoreErrors.join("; ")}`,
      hint: "The listed paths are still open and the worktree does not match HEAD."
    });
  }
  return rs;
}
function recordRevertPerfResult(perfStats, result) {
  if (!perfStats || !(result instanceof ResultSet) || perfStats.attemptedPaths > 0) {
    return;
  }
  for (const record of result.records) {
    let hasPath = false;
    for (const field of record.fields) {
      if (field.tag === "path") {
        hasPath = true;
      } else if (field.tag === "action" && field.value === "reverted") {
        perfStats.reverted += 1;
      } else if (field.tag === "warning") {
        perfStats.warnings += 1;
      } else if (field.tag === "error") {
        perfStats.errors += 1;
      }
    }
    if (hasPath) {
      perfStats.attemptedPaths += 1;
    }
  }
}
function restoreTargetKey(cl, file) {
  return `${cl}::${normalizePath(file.workspacePath)}`;
}
function shouldPrepareRestoreBlob(file, state) {
  if (file.action !== "edit" && file.action !== "delete" || !file.haveRev || file.haveRev === "0") {
    return false;
  }
  return !(file.action === "edit" && file.type === "text" && (state.chunkOwnership?.[file.depotPath] ?? []).length > 0);
}
function validationError(repoRel, blobSha, validation) {
  switch (validation.status) {
    case "blob":
      return void 0;
    case "invalid-id":
      return `refusing to materialize ${repoRel} from ${blobSha}: not a blob id`;
    case "non-blob":
      return `refusing to materialize ${repoRel} from ${blobSha}: object type is ${validation.type}, not blob`;
    case "missing":
    case "unreadable":
      return `refusing to materialize ${repoRel} from ${blobSha}: not a readable git object`;
  }
}
function prepareRestoreBlobPlan(targets, state, repoRoot, knownBlobIds) {
  const plan = /* @__PURE__ */ new Map();
  const blobShas = [];
  for (const target of targets) {
    if (!shouldPrepareRestoreBlob(target.file, state)) {
      continue;
    }
    const repoRel = path2.relative(repoRoot, target.file.workspacePath).split(path2.sep).join("/");
    const key = restoreTargetKey(target.cl, target.file);
    try {
      const blobSha = resolveHaveBlob(target.file.haveRev, repoRel, repoRoot);
      plan.set(key, { repoRel, blobSha });
      blobShas.push(blobSha);
    } catch (err) {
      plan.set(key, {
        repoRel,
        error: (err instanceof Error ? err : new Error(String(err))).message
      });
    }
  }
  const validations = validateBlobObjectsBatch(
    blobShas.filter((blobSha) => !knownBlobIds.has(blobSha)),
    repoRoot
  );
  for (const [key, entry] of plan) {
    if (!entry.blobSha) {
      continue;
    }
    const validation = knownBlobIds.has(entry.blobSha) ? { status: "blob" } : validations.get(entry.blobSha) ?? { status: "unreadable" };
    const error = validationError(entry.repoRel, entry.blobSha, validation);
    if (error) {
      plan.set(key, { repoRel: entry.repoRel, error });
    }
  }
  return plan;
}
function findOpenedInCl(state, abs, filterCl) {
  if (filterCl) {
    const key = normalizePath(abs);
    const file = state.changelists[filterCl]?.files.find((f) => normalizePath(f.workspacePath) === key);
    if (file) {
      return { cl: filterCl, file };
    }
  }
  return findOpenedFile(state, abs);
}
function applyChunkRestore(file, cl, state, repoRoot, fallbackCl = DEFAULT_CL) {
  const rel = path2.relative(repoRoot, file.workspacePath).split(path2.sep).join("/");
  const headBytes = readHeadWorktreeForm(repoRoot, rel);
  if (headBytes === null) {
    return { removeFromPending: false, error: "cannot read HEAD version for chunk revert" };
  }
  let workBytes;
  try {
    workBytes = fs.readFileSync(file.workspacePath);
  } catch (err) {
    return { removeFromPending: false, error: `cannot read workspace file: ${/* SAFETY: asserted as Error. */
    err.message}` };
  }
  const assignments = state.chunkOwnership?.[file.depotPath] ?? [];
  const reverted = materializeExcludingOwnership(headBytes, workBytes, assignments, cl, fallbackCl);
  try {
    fs.writeFileSync(file.workspacePath, reverted);
  } catch (err) {
    return { removeFromPending: true, warning: `un-opened but could not update workspace: ${/* SAFETY: asserted as Error. */
    err.message}` };
  }
  const restoredRel = path2.relative(repoRoot, file.workspacePath).split(path2.sep).join("/");
  const restoredHeadBytes = readHeadWorktreeForm(repoRoot, restoredRel);
  if (restoredHeadBytes !== null) {
    try {
      const written = fs.readFileSync(file.workspacePath);
      if (!restoredHeadBytes.equals(written)) {
        return { removeFromPending: true, staleHead: true };
      }
    } catch (err) {
      return {
        removeFromPending: true,
        warning: `could not confirm restored content against HEAD: ${/* SAFETY: asserted as Error. */
        err.message}`
      };
    }
  }
  return { removeFromPending: true };
}
async function confirmRestoredAgainstHead(repoRoot, rel, workspacePath, haveSha, restoredBytes, headSha) {
  if (headSha === null) {
    return null;
  }
  try {
    let expected;
    if (headSha !== void 0 && headSha === haveSha) {
      expected = restoredBytes;
    } else {
      const headBytes = await readHeadBlobAsync(repoRoot, rel);
      if (headBytes === null) {
        return null;
      }
      expected = await worktreeFormAsync(repoRoot, rel, { bytes: headBytes });
    }
    const restored = fs.readFileSync(workspacePath);
    if (!expected.equals(restored)) {
      return { removeFromPending: true, staleHead: true };
    }
  } catch (err) {
    return {
      removeFromPending: true,
      warning: `could not confirm restored content against HEAD: ${/* SAFETY: asserted as Error. */
      err.message}`
    };
  }
  return null;
}
async function applyRestore(file, repoRoot, headShaByRel, restorePlan) {
  switch (file.action) {
    case "edit": {
      if (!file.haveRev || file.haveRev === "0") {
        const rel = path2.relative(repoRoot, file.workspacePath).split(path2.sep).join("/");
        const headBlob = await readHeadBlobAsync(repoRoot, rel);
        if (headBlob === null) {
          try {
            if (fs.existsSync(file.workspacePath)) {
              fs.unlinkSync(file.workspacePath);
            }
            return { removeFromPending: true };
          } catch (err) {
            return {
              removeFromPending: true,
              warning: `un-opened but could not remove workspace file: ${/* SAFETY: asserted as Error. */
              err.message}`
            };
          }
        }
        const headBytes = await worktreeFormAsync(repoRoot, rel, { bytes: headBlob });
        let workBytes;
        try {
          workBytes = fs.readFileSync(file.workspacePath);
        } catch (err) {
          return {
            removeFromPending: false,
            error: `cannot read workspace file: ${/* SAFETY: asserted as Error. */
            err.message}`
          };
        }
        if (headBytes.equals(workBytes)) {
          return { removeFromPending: true };
        }
        return {
          removeFromPending: false,
          error: `cannot restore (no recorded have-revision for ${file.action})`
        };
      }
      const editRel = path2.relative(repoRoot, file.workspacePath).split(path2.sep).join("/");
      let editBytes;
      let editHaveSha;
      if (!restorePlan || restorePlan.error || !restorePlan.blobSha) {
        return {
          removeFromPending: false,
          error: `cannot restore from blob ${file.haveRev}: ${restorePlan?.error ?? "restore blob was not prevalidated"}`
        };
      }
      try {
        editHaveSha = restorePlan.blobSha;
        editBytes = await worktreeFormAsyncValidatedBlob(repoRoot, editRel, editHaveSha);
      } catch (err) {
        return {
          removeFromPending: false,
          error: `cannot restore from blob ${file.haveRev}: ${/* SAFETY: asserted as Error. */
          err.message}`
        };
      }
      try {
        writeWorktreeBytes(repoRoot, editRel, editBytes);
      } catch (err) {
        return {
          removeFromPending: false,
          warning: `left open because the workspace could not be updated: ${/* SAFETY: asserted as Error. */
          err.message}`
        };
      }
      const editOutcome = await confirmRestoredAgainstHead(
        repoRoot,
        editRel,
        file.workspacePath,
        editHaveSha,
        editBytes,
        headShaByRel?.get(editRel)
      );
      if (editOutcome) {
        return editOutcome;
      }
      return { removeFromPending: true };
    }
    case "delete": {
      if (!file.haveRev || file.haveRev === "0") {
        return {
          removeFromPending: false,
          error: `cannot restore (no recorded have-revision for ${file.action})`
        };
      }
      const deleteRel = path2.relative(repoRoot, file.workspacePath).split(path2.sep).join("/");
      let deleteBytes;
      let deleteHaveSha;
      if (!restorePlan || restorePlan.error || !restorePlan.blobSha) {
        return {
          removeFromPending: false,
          error: `cannot restore from blob ${file.haveRev}: ${restorePlan?.error ?? "restore blob was not prevalidated"}`
        };
      }
      try {
        deleteHaveSha = restorePlan.blobSha;
        deleteBytes = await worktreeFormAsyncValidatedBlob(repoRoot, deleteRel, deleteHaveSha);
      } catch (err) {
        return {
          removeFromPending: false,
          error: `cannot restore from blob ${file.haveRev}: ${/* SAFETY: asserted as Error. */
          err.message}`
        };
      }
      try {
        writeWorktreeBytes(repoRoot, deleteRel, deleteBytes);
      } catch (err) {
        return {
          removeFromPending: false,
          warning: `left open because the workspace could not be updated: ${/* SAFETY: asserted as Error. */
          err.message}`
        };
      }
      const deleteOutcome = await confirmRestoredAgainstHead(
        repoRoot,
        deleteRel,
        file.workspacePath,
        deleteHaveSha,
        deleteBytes,
        headShaByRel?.get(deleteRel)
      );
      if (deleteOutcome) {
        return deleteOutcome;
      }
      return { removeFromPending: true };
    }
    case "add": {
      try {
        if (fs.existsSync(file.workspacePath)) {
          fs.unlinkSync(file.workspacePath);
        }
        return { removeFromPending: true };
      } catch (err) {
        return {
          removeFromPending: true,
          warning: `un-opened but could not remove workspace file: ${/* SAFETY: asserted as Error. */
          err.message}`
        };
      }
    }
    case "branch":
    case "integrate":
      return {
        removeFromPending: false,
        error: `revert for action '${file.action}' is not yet implemented`
      };
    default:
      return {
        removeFromPending: false,
        error: `unknown action '${file.action}'`
      };
  }
}

export {
  createRevertProgressReporter,
  registerRevert,
  revertOpenedFiles
};
