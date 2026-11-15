import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  assertNoMissingWorkspaceOpened
} from "./chunk-CIQZB5VU.js";
import {
  awaitBarrier,
  deleteMergeTransaction,
  readMergeTransaction
} from "./chunk-XKYPAPXZ.js";
import {
  readConflicts
} from "./chunk-M3UCV6DB.js";
import {
  assertPathNotStaged,
  stagedIndexPaths
} from "./chunk-B5K2X74M.js";
import {
  ResultSet
} from "./chunk-LALMPOE7.js";
import {
  ConfigResolver,
  assertNoCarryJournal,
  assertNotSymlink,
  depotToRepoRel,
  runCommand
} from "./chunk-IPXSZ7BA.js";
import {
  DEFAULT_CL,
  DEFAULT_STREAM,
  SUBMIT_LOCK_STALE_MS,
  currentStream,
  dropAssignments,
  hashObjectForPath,
  hashObjectForPathNoWrite,
  hashObjectNoWriteBatch,
  hashObjectWriteBatchAsync,
  lookupBlobsAtBatch,
  materializeWithOwnership,
  mutatePending,
  mutateState,
  mutateStreams,
  pal,
  pruneEmptyNamedChangelists,
  readHeadWorktreeForm,
  readPending,
  readStreams,
  revParse,
  unionChangedPaths,
  updateRefCas,
  withLock,
  worktreeForm
} from "./chunk-EV4QPXXP.js";
import {
  ensureRepoLayout,
  readHeadDirect,
  resolveRefViaFs,
  scratchIndexPath,
  submitAtomicDir
} from "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/commands/submit.ts
import path from "node:path";

// src/git/indexRefresh.ts
var NULL_OID = "0000000000000000000000000000000000000000";
function indexRefreshBackoffMs(attempt) {
  const base = Math.min(400, 10 * 2 ** Math.min(attempt, 5));
  return base + Math.floor(Math.random() * base);
}
function sleepForContention(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
async function refreshUserIndexFromCommit(repoRoot, commit, paths) {
  if (paths.length === 0) {
    return;
  }
  const ls = pal.commit.lsTreeInfoZ(commit, paths, repoRoot);
  if (ls.status !== 0) {
    process.stderr.write(
      `soda: warning: could not read the commit tree to refresh the git index for path(s): ${ls.stderr.trim() || "unknown error"}. Run 'git reset -- ${paths.join(" ")}' to clear any stale index entry.
`
    );
    return;
  }
  const treeEntries = /* @__PURE__ */ new Map();
  for (const entry of ls.stdout.split("\0")) {
    if (!entry) {
      continue;
    }
    const tab = entry.indexOf("	");
    if (tab < 0) {
      continue;
    }
    const m = entry.slice(0, tab).match(/^(\d+) \w+ ([0-9a-f]+)$/);
    if (!m) {
      continue;
    }
    treeEntries.set(entry.slice(tab + 1), { mode: m[1], oid: m[2] });
  }
  const lines = [];
  for (const rel of paths) {
    const found = treeEntries.get(rel);
    if (!found) {
      lines.push(`0 ${NULL_OID}	${rel}`);
      continue;
    }
    lines.push(`${found.mode} ${found.oid}	${rel}`);
  }
  if (lines.length === 0) {
    return;
  }
  const indexInfo = `${lines.join("\n")}
`;
  const attempts = 6;
  let lastStderr = "";
  for (let attempt = 0; attempt < attempts; attempt += 1) {
    const r = pal.index.updateIndexInfo(indexInfo, { cwd: repoRoot });
    if (r.status === 0) {
      return;
    }
    lastStderr = r.stderr.trim();
    if (attempt < attempts - 1) {
      await sleepForContention(indexRefreshBackoffMs(attempt));
    }
  }
  process.stderr.write(
    `soda: warning: could not refresh the git index for path(s) after ${attempts} attempts: ${lastStderr || "unknown error"}. Run 'git reset -- ${paths.join(" ")}' to clear any stale index entry.
`
  );
}

// src/commands/submit.ts
function registerSubmit(globals) {
  return async (cmdOpts) => {
    return runCommand("submit", globals, async (ctx) => {
      const perf = ctx.globals.perf;
      if (!perf) {
        return submitChangelist(ctx, cmdOpts);
      }
      const phaseName = "submit:commit";
      perf.startSpan(phaseName);
      const stats = { submittedFiles: 0, alreadySubmitted: false };
      try {
        const result = await submitChangelist(ctx, cmdOpts, stats);
        perf.endSpan(phaseName, { outcome: "success", ...stats });
        return result;
      } catch (error) {
        perf.endSpan(phaseName, { outcome: "error", ...stats });
        throw error;
      }
    });
  };
}
async function submitChangelist(ctx, cmdOpts, perfStats) {
  return withLock(
    submitAtomicDir(ctx.workspaceDir, ctx.wtName),
    async () => submitChangelistUnlocked(ctx, cmdOpts, perfStats),
    { stale: SUBMIT_LOCK_STALE_MS }
  );
}
async function submitChangelistUnlocked(ctx, cmdOpts, perfStats) {
  const cl = cmdOpts.c ?? DEFAULT_CL;
  const head = readHeadDirect(ctx.repoRoot);
  assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "submitting");
  if (readMergeTransaction(ctx.workspaceDir, ctx.wtName)) {
    return finalizeMerge(ctx, cmdOpts, perfStats);
  }
  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === void 0) {
    streams = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === void 0) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  const stream = currentStream(streams, ctx.wtName);
  const onStream = stream !== DEFAULT_STREAM;
  if (!head.ref && !onStream) {
    throw new SodaError({
      sdMessage: "soda: cannot submit on detached HEAD.",
      hint: "Check out a branch with 'git switch <branch>' first, or 'sd stream switch <name>'."
    });
  }
  const targetRef = onStream ? `refs/sd/streams/${stream}` : head.ref;
  const targetLabel = onStream ? `stream ${stream}` : targetRef.replace(/^refs\/heads\//, "");
  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const ch = pending.changelists[cl];
  if (!ch || ch.files.length === 0) {
    const alreadySubmitted = alreadySubmittedFromSelfHeal(ctx, cl);
    if (alreadySubmitted) {
      if (perfStats) {
        perfStats.alreadySubmitted = true;
        perfStats.submittedFiles = 0;
      }
      return alreadySubmitted;
    }
    throw new SodaError({
      sdMessage: `soda: changelist ${cl} has no files to submit.`
    });
  }
  assertDefaultSubmitDescription(cmdOpts, cl);
  const candidateDescription = cmdOpts.d ?? ch.description;
  const description = candidateDescription ?? `Submitted from soda CL ${cl}`;
  const result = await withLock(ctx.workspaceDir, async () => {
    const lockedPending = readPending(ctx.workspaceDir, ctx.wtName);
    const lockedCh = lockedPending.changelists[cl];
    if (!lockedCh || lockedCh.files.length === 0) {
      throw new SodaError({
        sdMessage: `soda: changelist ${cl} has no files to submit.`
      });
    }
    assertNoMissingWorkspaceOpened(lockedCh.files);
    const lockedSubmitBlocked = Array.isArray(lockedCh.blocks) ? lockedCh.blocks.some((block) => block?.op === "submit") : false;
    if (lockedSubmitBlocked) {
      throw new SodaError({
        sdMessage: `soda: changelist ${cl} is blocked from submitting.`,
        hint: `Run 'sd change -a ${cl}' to unmark submit blocking for this changelist.`
      });
    }
    const isNotSubmittable = (
      /* SAFETY: asserted as { protected?: boolean }. */
      lockedCh.protected === true || /* SAFETY: asserted as { allowSubmit?: boolean }. */
      lockedCh.allowSubmit === false || /* SAFETY: asserted as { submitAllowed?: boolean }. */
      lockedCh.submitAllowed === false || /* SAFETY: asserted as { notSubmittable?: boolean }. */
      lockedCh.notSubmittable === true || /* SAFETY: asserted as { submittable?: boolean }. */
      lockedCh.submittable === false
    );
    if (isNotSubmittable) {
      throw new SodaError({
        sdMessage: `soda: changelist ${cl} is marked not submittable.`,
        hint: `Run 'sd change -a ${cl}' to allow submit for this changelist.`
      });
    }
    assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "submitting");
    const stagedPaths = stagedIndexPaths(ctx.repoRoot);
    for (const file of lockedCh.files) {
      const rel = relRepoPath(file.workspacePath, ctx.repoRoot);
      assertPathNotStaged(file.depotPath, rel, stagedPaths);
    }
    const carried = readConflicts(ctx.workspaceDir, ctx.wtName).conflicts;
    if (carried.length > 0) {
      const conflictedPaths = new Set(carried.map((c) => c.path));
      const blocked = lockedCh.files.map((f) => depotToRepoRel(f.depotPath)).filter((rel) => conflictedPaths.has(rel));
      if (blocked.length > 0) {
        const many = blocked.length > 1;
        throw new SodaError({
          sdMessage: `soda: cannot submit; unresolved carried conflict in ${blocked.join(", ")}.`,
          hint: `Edit ${many ? "each file" : "the file"} to remove the <<<<<<< / ======= / >>>>>>> markers, then run 'sd resolve ${blocked[0]}'${many ? " for each path" : ""} to clear it, then re-run submit. 'sd conflicts' lists every carried conflict.`
        });
      }
    }
    ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
    const idxPath = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
    if (fs.existsSync(idxPath)) {
      fs.rmSync(idxPath, { force: true });
    }
    const env = { ...process.env, GIT_INDEX_FILE: idxPath };
    if (head.sha) {
      const r = pal.index.readTree(head.sha, { cwd: ctx.repoRoot, env });
      if (r.status !== 0) {
        throw new Error(`read-tree failed: ${r.stderr}`);
      }
    }
    const submittedDepotFiles = [];
    const committedEntries = [];
    const indexInfoLines = [];
    const headBlobRels = lockedCh.files.filter(
      (f) => f.action === "edit" && f.type === "text" && (lockedPending.chunkOwnership?.[f.depotPath]?.length ?? 0) > 0
    ).map((f) => relRepoPath(f.workspacePath, ctx.repoRoot));
    const headBlobShas = head.sha && headBlobRels.length > 0 ? lookupBlobsAtBatch(head.sha, headBlobRels, ctx.repoRoot) : /* @__PURE__ */ new Map();
    const headBlobs = /* @__PURE__ */ new Map();
    for (const [rel, sha] of headBlobShas) {
      headBlobs.set(rel, sha === null ? null : worktreeForm(ctx.repoRoot, rel, { blobSha: sha }));
    }
    const records = [];
    for (const f of lockedCh.files) {
      const rel = relRepoPath(f.workspacePath, ctx.repoRoot);
      if (f.action === "delete") {
        const r = pal.index.updateIndexForceRemove(rel, { cwd: ctx.repoRoot, env });
        if (r.status !== 0) {
          throw new Error(`update-index --force-remove ${rel}: ${r.stderr}`);
        }
        if (fs.existsSync(f.workspacePath)) {
          fs.rmSync(f.workspacePath, { force: true });
        }
        records.push({ depotPath: f.depotPath, rel, action: "delete" });
        continue;
      }
      assertNotSymlink(f.workspacePath, f.depotPath);
      const headBytes = f.action === "edit" && f.type === "text" ? headBlobs.get(rel) ?? null : null;
      if (headBytes !== null) {
        const worktreeBytes = fs.readFileSync(f.workspacePath);
        const assignments = lockedPending.chunkOwnership?.[f.depotPath] ?? [];
        const fallback = assignments.length > 0 ? DEFAULT_CL : cl;
        const content = materializeWithOwnership(headBytes, worktreeBytes, assignments, cl, fallback);
        records.push({
          depotPath: f.depotPath,
          rel,
          action: (
            /* SAFETY: asserted as "edit" | "add". */
            f.action
          ),
          mode: currentFileMode(f.workspacePath),
          content,
          wholeFile: content === worktreeBytes || content.equals(worktreeBytes)
        });
      } else {
        records.push({
          depotPath: f.depotPath,
          rel,
          action: (
            /* SAFETY: asserted as "edit" | "add". */
            f.action
          ),
          mode: currentFileMode(f.workspacePath),
          wholeFile: true
        });
      }
    }
    const batchRels = records.filter((r) => r.wholeFile).map((r) => r.rel);
    const batchOids = batchRels.length > 0 ? await hashObjectWriteBatchAsync(batchRels, ctx.repoRoot) : [];
    let batchIdx = 0;
    for (const r of records) {
      if (r.action === "delete") {
        continue;
      }
      r.blob = r.wholeFile ? batchOids[batchIdx++] : hashObjectForPath(
        /* SAFETY: asserted as Buffer. */
        r.content,
        ctx.repoRoot,
        r.rel
      );
    }
    for (const r of records) {
      if (r.action !== "delete") {
        indexInfoLines.push(`${r.mode} ${r.blob}	${r.rel}`);
      }
      committedEntries.push(
        r.action === "delete" ? { rel: r.rel, action: "delete" } : { rel: r.rel, action: r.action, blob: r.blob, mode: r.mode }
      );
      submittedDepotFiles.push(r.depotPath);
    }
    if (indexInfoLines.length > 0) {
      const staged = pal.index.updateIndexInfo(`${indexInfoLines.join("\n")}
`, { cwd: ctx.repoRoot, env });
      if (staged.status !== 0) {
        throw new Error(`update-index --index-info: ${staged.stderr}`);
      }
    }
    const wt = pal.index.writeTree({ cwd: ctx.repoRoot, env });
    if (wt.status !== 0) {
      throw new Error(`write-tree: ${wt.stderr}`);
    }
    const tree = wt.stdout.trim();
    const resolver = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
    const ct = pal.commit.commitTree(resolver.gitConfigArgs(), tree, description, head.sha ? [head.sha] : [], { cwd: ctx.repoRoot });
    if (ct.status !== 0) {
      throw new Error(`commit-tree: ${ct.stderr}`);
    }
    const newSha = ct.stdout.trim();
    const curHeadOnRef = resolveRefViaFs(ctx.repoRoot, targetRef) ?? revParse(targetRef, ctx.repoRoot);
    if (curHeadOnRef !== head.sha) {
      throw new SodaError({
        sdMessage: `soda: ${targetLabel} moved during submit (now ${curHeadOnRef}; was ${head.sha}). Sync and try again.`
      });
    }
    updateRefCas(targetRef, newSha, head.sha, ctx.repoRoot);
    if (onStream) {
      const mv = pal.refs.updateRefNoDeref("HEAD", newSha, ctx.repoRoot);
      if (mv.status !== 0) {
        throw new Error(`failed to advance detached HEAD: ${mv.stderr}`);
      }
    }
    await refreshUserIndexFromCommit(ctx.repoRoot, newSha, committedEntries.map((e) => e.rel));
    return { newSha, files: submittedDepotFiles };
  });
  const submittedAs = result.newSha;
  await awaitBarrier(ctx.workspaceDir, "submit-barrier");
  const submittedSet = new Set(result.files);
  let cleanupError = null;
  try {
    await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
      const now = (/* @__PURE__ */ new Date()).toISOString();
      for (const [clName, c] of Object.entries(state.changelists)) {
        const kept = [];
        let changed = false;
        for (const f of c.files) {
          if (!submittedSet.has(f.depotPath)) {
            kept.push(f);
            continue;
          }
          if (clName === cl) {
            changed = true;
            continue;
          }
          if (isConsumedBySubmit(ctx.repoRoot, f.workspacePath)) {
            changed = true;
            dropAssignments(state.chunkOwnership, f.depotPath, clName);
            continue;
          }
          kept.push(f);
        }
        c.files = kept;
        if (changed) {
          c.updatedAt = now;
        }
      }
      for (const depotPath of submittedSet) {
        dropAssignments(state.chunkOwnership, depotPath, cl);
      }
      pruneEmptyNamedChangelists(state);
    });
    await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
      s.lastKnownHEAD = result.newSha;
      s.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
    });
    if (onStream) {
      await mutateStreams(ctx.workspaceDir, (s) => {
        if (s.streams[stream]) {
          s.streams[stream].tip = result.newSha;
        }
      });
    }
  } catch (err) {
    cleanupError = err instanceof Error ? err.message : String(err);
    process.stderr.write(
      `soda: warning: post-commit cleanup failed after submitting ${result.newSha}: ${cleanupError}
`
    );
  }
  if (perfStats) {
    perfStats.submittedFiles = result.files.length;
  }
  return submitSuccessResult(cl, submittedAs, result.files, false, cleanupError);
}
function alreadySubmittedFromSelfHeal(ctx, cl) {
  if (!ctx.staleOpenedRepair.removed.some((entry) => entry.clName === cl)) {
    return null;
  }
  const head = readHeadDirect(ctx.repoRoot).sha;
  if (!head) {
    return null;
  }
  return submitSuccessResult(cl, head, [], true, null);
}
function submitSuccessResult(cl, submittedAs, files, alreadySubmitted, cleanupError) {
  const fields = [
    { tag: "submittedChange", value: submittedAs },
    { tag: "commit", value: submittedAs }
  ];
  if (alreadySubmitted) {
    fields.push({ tag: "alreadySubmitted", value: true });
  }
  if (cleanupError !== null) {
    fields.push({ tag: "cleanupError", value: cleanupError });
  }
  const rs = new ResultSet("submit");
  rs.addRecord(
    fields,
    `Submitting change ${cl}.
Locking ${files.length} file(s).` + files.map((f) => `
${f}#head - submitted`).join("") + `
Change ${cl} submitted as ${submittedAs}.`
  );
  return rs;
}
function relRepoPath(absPath, repoRoot) {
  return path.relative(repoRoot, absPath).split("\\").join("/");
}
function isRealDefaultSubmitDescription(description) {
  const trimmed = description?.trim();
  return trimmed !== void 0 && trimmed.length > 0 && trimmed.toLowerCase() !== DEFAULT_CL;
}
function assertDefaultSubmitDescription(cmdOpts, cl) {
  const rejectsDefaultDescription = cmdOpts.d !== void 0 && !isRealDefaultSubmitDescription(cmdOpts.d);
  const rejectsMissingExplicitDefaultDescription = cmdOpts.c === DEFAULT_CL && cmdOpts.d === void 0;
  if (cl === DEFAULT_CL && (rejectsDefaultDescription || rejectsMissingExplicitDefaultDescription)) {
    throw new SodaError({
      sdMessage: "soda: submitting the default changelist requires a real description.",
      hint: "Run 'sd submit -d <description>'."
    });
  }
}
function isConsumedBySubmit(repoRoot, absPath) {
  const rel = relRepoPath(absPath, repoRoot);
  const headBytes = readHeadWorktreeForm(repoRoot, rel);
  if (!fs.existsSync(absPath)) {
    return headBytes === null;
  }
  return headBytes !== null && fs.readFileSync(absPath).equals(headBytes);
}
function currentFileMode(absPath) {
  try {
    const st = fs.statSync(absPath);
    if ((st.mode & 73) !== 0 && process.platform !== "win32") {
      return "100755";
    }
  } catch {
  }
  return "100644";
}
function mergeDescription(t) {
  if (t.remote) {
    return `Merge ${t.remote.name}/${t.remote.branch} into stream`;
  }
  return `Merge ${t.incomingCommit} into stream`;
}
function isPathConsumedByCommit(repoRoot, commit, rel) {
  const abs = path.join(repoRoot, rel);
  const ls = pal.commit.lsTreePath(commit, rel, repoRoot);
  const m = ls.stdout.trim().match(/^(\d+) \w+ ([0-9a-f]+)\t/);
  const commitMode = m ? m[1] : null;
  const commitBlob = m ? m[2] : null;
  if (!fs.existsSync(abs)) {
    return commitBlob === null;
  }
  if (commitBlob === null) {
    return false;
  }
  return hashObjectForPathNoWrite(fs.readFileSync(abs), repoRoot, rel) === commitBlob && currentFileMode(abs) === commitMode;
}
function buildConsumedProbe(repoRoot, commit, paths) {
  const perPath = (rel) => isPathConsumedByCommit(repoRoot, commit, rel);
  if (paths.length === 0) {
    return perPath;
  }
  const ls = pal.commit.lsTreeInfoZ(commit, paths, repoRoot);
  if (ls.status !== 0) {
    return perPath;
  }
  const treeEntries = /* @__PURE__ */ new Map();
  for (const entry of ls.stdout.split("\0")) {
    if (!entry) {
      continue;
    }
    const tab = entry.indexOf("	");
    if (tab < 0) {
      continue;
    }
    const m = entry.slice(0, tab).match(/^(\d+) \w+ ([0-9a-f]+)$/);
    if (!m) {
      continue;
    }
    treeEntries.set(entry.slice(tab + 1), { mode: m[1], oid: m[2] });
  }
  const present = new Set(paths.filter((rel) => fs.existsSync(path.join(repoRoot, rel))));
  const needsHash = paths.filter((rel) => present.has(rel) && treeEntries.has(rel));
  const worktreeOids = /* @__PURE__ */ new Map();
  if (needsHash.length > 0) {
    try {
      const oids = hashObjectNoWriteBatch(needsHash, repoRoot);
      for (let i = 0; i < needsHash.length; i += 1) {
        worktreeOids.set(needsHash[i], oids[i]);
      }
    } catch {
      return perPath;
    }
  }
  return (rel) => {
    const found = treeEntries.get(rel);
    if (!present.has(rel)) {
      return found === void 0;
    }
    if (found === void 0) {
      return false;
    }
    const worktreeOid = worktreeOids.get(rel);
    if (worktreeOid === void 0) {
      return perPath(rel);
    }
    return worktreeOid === found.oid && currentFileMode(path.join(repoRoot, rel)) === found.mode;
  };
}
async function finalizeMerge(ctx, cmdOpts, perfStats) {
  const result = await withLock(ctx.workspaceDir, async () => {
    const t = readMergeTransaction(ctx.workspaceDir, ctx.wtName);
    if (!t) {
      throw new SodaError({ sdMessage: "soda: the pending merge was already finalized." });
    }
    const carried = readConflicts(ctx.workspaceDir, ctx.wtName).conflicts;
    if (carried.length > 0) {
      const paths = carried.map((c) => c.path).join(", ");
      throw new SodaError({
        sdMessage: `soda: cannot submit; ${carried.length} unresolved conflict(s) in the pending merge: ${paths}.`,
        hint: `Resolve each with 'sd resolve <file> -a <ref>' (or edit it and run 'sd resolve <file>'), then submit. 'sd conflicts' lists every unresolved path.`
      });
    }
    const curTip = resolveRefViaFs(ctx.repoRoot, t.targetRef) ?? revParse(t.targetRef, ctx.repoRoot);
    if (curTip !== t.currentCommit) {
      throw new SodaError({
        sdMessage: `soda: ${t.targetRef} moved during the merge (now ${curTip ?? "missing"}; was ${t.currentCommit}).`,
        hint: "Re-run 'sd pull' to rebuild the merge, then submit."
      });
    }
    ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
    const conflictPaths = t.conflictPaths.filter(
      (entry) => isRuntimeString(entry) && entry.length > 0
    );
    const union = unionChangedPaths(ctx.repoRoot, t.base, t.currentCommit, t.incomingCommit);
    let tree;
    if (conflictPaths.length === 0) {
      tree = t.partialTree;
    } else {
      const idxPath = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
      if (fs.existsSync(idxPath)) {
        fs.rmSync(idxPath, { force: true });
      }
      const env = { ...process.env, GIT_INDEX_FILE: idxPath };
      const rt = pal.index.readTree(t.partialTree, { cwd: ctx.repoRoot, env });
      if (rt.status !== 0) {
        throw new Error(`read-tree failed: ${rt.stderr}`);
      }
      for (const rel of conflictPaths) {
        const abs = path.join(ctx.repoRoot, rel);
        if (!fs.existsSync(abs)) {
          const r2 = pal.index.updateIndexForceRemovePathspec(rel, { cwd: ctx.repoRoot, env });
          if (r2.status !== 0) {
            throw new Error(`update-index --force-remove ${rel}: ${r2.stderr}`);
          }
          continue;
        }
        assertNotSymlink(abs, rel);
        const blob = hashObjectForPath(fs.readFileSync(abs), ctx.repoRoot, rel);
        const mode = currentFileMode(abs);
        const r = pal.index.updateIndexCacheinfo(mode, blob, rel, { cwd: ctx.repoRoot, env });
        if (r.status !== 0) {
          throw new Error(`update-index --add ${rel}: ${r.stderr}`);
        }
      }
      const wt = pal.index.writeTree({ cwd: ctx.repoRoot, env });
      if (wt.status !== 0) {
        throw new Error(`write-tree: ${wt.stderr}`);
      }
      tree = wt.stdout.trim();
    }
    const resolver = new ConfigResolver({ repoRoot: ctx.repoRoot, workspaceDir: ctx.workspaceDir, homeDir: ctx.homeDir });
    assertDefaultSubmitDescription(cmdOpts, DEFAULT_CL);
    const description = cmdOpts.d ?? mergeDescription(t);
    const ct = pal.commit.commitTree(resolver.gitConfigArgs(), tree, description, [t.currentCommit, t.incomingCommit], { cwd: ctx.repoRoot });
    if (ct.status !== 0) {
      throw new Error(`commit-tree: ${ct.stderr}`);
    }
    const newSha = ct.stdout.trim();
    updateRefCas(t.targetRef, newSha, t.currentCommit, ctx.repoRoot);
    const head = readHeadDirect(ctx.repoRoot);
    if (head.ref !== t.targetRef) {
      const mv = pal.refs.updateRefNoDeref("HEAD", newSha, ctx.repoRoot);
      if (mv.status !== 0) {
        throw new Error(`failed to advance detached HEAD: ${mv.stderr}`);
      }
    }
    if (t.origin === "sidequest-refresh") {
      const { completeSidequestRefreshAfterMerge } = await import("./sidequest-RD6NSZED.js");
      await completeSidequestRefreshAfterMerge(ctx, t);
    }
    deleteMergeTransaction(ctx.workspaceDir, ctx.wtName);
    await refreshUserIndexFromCommit(ctx.repoRoot, newSha, union);
    return { newSha, union, txn: t };
  });
  const unionSet = new Set(result.union);
  if (perfStats) {
    perfStats.submittedFiles = result.union.length;
  }
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const now = (/* @__PURE__ */ new Date()).toISOString();
    const probePaths = /* @__PURE__ */ new Set();
    for (const c of Object.values(state.changelists)) {
      for (const f of c.files) {
        const rel = depotToRepoRel(f.depotPath);
        if (rel && unionSet.has(rel)) {
          probePaths.add(rel);
        }
      }
    }
    const isConsumed = buildConsumedProbe(ctx.repoRoot, result.newSha, [...probePaths]);
    for (const [clName, c] of Object.entries(state.changelists)) {
      const before = c.files.length;
      const kept = [];
      for (const f of c.files) {
        const rel = depotToRepoRel(f.depotPath);
        if (!rel) {
          kept.push(f);
          continue;
        }
        const consumed = unionSet.has(rel) && isConsumed(rel);
        if (consumed) {
          dropAssignments(state.chunkOwnership, f.depotPath, clName);
        } else {
          kept.push(f);
        }
      }
      c.files = kept;
      if (c.files.length !== before) {
        c.updatedAt = now;
      }
    }
  });
  await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
    s.lastKnownHEAD = result.newSha;
    s.lastReconcileAt = (/* @__PURE__ */ new Date()).toISOString();
  });
  const targetStream = result.txn.targetRef.match(/^refs\/sd\/streams\/(.+)$/)?.[1];
  if (targetStream) {
    await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.streams[targetStream]) {
        s.streams[targetStream].tip = result.newSha;
      }
    });
  }
  const rs = new ResultSet("submit");
  rs.addRecord(
    [
      { tag: "status", value: "merged" },
      { tag: "commit", value: result.newSha },
      { tag: "parents", value: `${result.txn.currentCommit},${result.txn.incomingCommit}` },
      { tag: "target", value: result.txn.targetRef }
    ],
    `Finalized merge as a 2-parent commit ${result.newSha}.`
  );
  return rs;
}

export {
  refreshUserIndexFromCommit,
  registerSubmit,
  submitChangelist,
  finalizeMerge
};
