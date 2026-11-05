import { fs } from "../platform/hostFs.js";
import { assertResolvedChunkOwnership } from "../chunks/preflight.js";
import path from "node:path";
import { createHash, randomUUID } from "node:crypto";
import { ResultSet, type ResultField } from "../domain/ResultSet.js";
import { assertNotSymlink, depotToRepoRel, runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { mutatePending, mutateState, readPending } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { readMergeTransaction, writeMergeTransactionDirect, deleteMergeTransaction } from "../workspace/mergeTransaction.js";
import { unionChangedPaths } from "../merge/mergeCommits.js";
import { assertNoCarryJournal, guardedMutation } from "../workspace/carryJournal.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import { pal } from "../git/pal.js";
import { hashObjectForPath, hashObjectForPathNoWrite, hashObjectNoWriteBatch, hashObjectWriteBatchAsync, lookupBlobAt, revParse } from "../git/plumbing.js";
import { resolveRefViaFs } from "../git/head.js";
import { ConfigResolver } from "../config/resolver.js";
import { readHeadDirect } from "../git/head.js";
import { worktreeForm } from "../git/materialize.js";
import { checkpointChangelists, projectCheckpointOwnership, resolveCheckpointOwnership, type OwnershipResolution } from "../chunks/ownership.js";
import { readTextOwnershipSnapshot } from "../chunks/store.js";
import { prepareOwnershipConsumption } from "../chunks/consume.js";
import { ownershipPendingRevision, readOwnershipOperation, readOwnershipWorkImage, resumeOwnershipOperation, stageOwnershipOperation } from "../chunks/operation.js";
import { ownershipWorkDigest } from "../chunks/workDigest.js";
import type { OwnershipTransition } from "../chunks/checkpoint.js";
import type { OwnershipTransitionPreparation } from "../chunks/transition.js";
import { writeOwnershipEvidence } from "../chunks/evidence.js";
import { captureOwnershipIndex, refreshOwnershipIndexWithRetry } from "../git/ownershipIndex.js";
import { readOwnershipSubmitReceipt, writeOwnershipSubmitReceipt } from "../workspace/submitReceipt.js";
import { DEFAULT_CL, DEFAULT_STREAM } from "../domain/types.js";
import { scratchIndexPath, ensureRepoLayout, pendingPath, submitAtomicDir } from "../workspace/paths.js";
import { withLock, SUBMIT_LOCK_STALE_MS } from "../workspace/locks.js";
import { awaitBarrier } from "../workspace/testBarrier.js";
import { assertPathNotStaged, stagedIndexPaths } from "./stagedIndex.js";
import { assertNoMissingWorkspaceOpened } from "../reconcile/missingWorkspaceOpened.js";
import type { SdGlobalOpts } from "../domain/types.js";
import type { SdContext } from "../context.js";
import type { MergeTransaction } from "../domain/types.js";
import { isRuntimeString } from "../domain/runtime-type.js";

interface SubmitPerfStats {
  submittedFiles: number;
  alreadySubmitted: boolean;
}

/**
 * sd submit [-c <cl>] [-d <description>] — commit opened files to git.
 *
 * Mechanics:
 *   1. Lock pending.json
 *   2. Identify target CL files
 *   3. Read HEAD via fs (no git spawn)
 *   4. Refuse if HEAD is detached
 *   5. Hash-object new blob content for edit/add
 *   6. Build tree via scratch index:
 *        cp .git/index → scratch.idx; or seed from HEAD via read-tree
 *        update-index for each opened file
 *        write-tree
 *   7. commit-tree -p HEAD -m <desc>
 *   8. CAS update-ref refs/heads/<branch>
 *   9. Remove submitted files from pending CL
 *
 * The submitted change is identified by its commit sha. There is no separate
 * changelist number to mint or record; the sha IS the identity.
 *
 * The user's .git/index is NEVER touched (I2). All staging happens through
 * GIT_INDEX_FILE pointed at our scratch index file.
 */
export function registerSubmit(globals: SdGlobalOpts) {
  return async (cmdOpts: { c?: string; d?: string }) => {
    return runCommand("submit", globals, async (ctx) => {
      const perf = ctx.globals.perf;
      if (!perf) {
        return submitChangelist(ctx, cmdOpts);
      }
      const phaseName = "submit:commit";
      perf.startSpan(phaseName);
      const stats: SubmitPerfStats = { submittedFiles: 0, alreadySubmitted: false };
      try {
        const result = await submitChangelist(ctx, cmdOpts, stats);
        perf.endSpan(phaseName, { outcome: "success", ...stats });
        return result;
      } catch (error) {
        perf.endSpan(phaseName, { outcome: "error", ...stats });
        throw error;
      }
    }, { ownershipRecoveryAccess: { command: "submit", args: submitOperationArgs(cmdOpts) } });
  };
}

export async function submitChangelist(
  ctx: SdContext,
  cmdOpts: { c?: string; d?: string },
  perfStats?: SubmitPerfStats,
): Promise<ResultSet> {
  return guardedMutation(ctx.workspaceDir, ctx.wtName, "submitting", () => withLock(
    submitAtomicDir(ctx.workspaceDir, ctx.wtName),
    async () => submitChangelistUnlocked(ctx, cmdOpts, perfStats),
    { stale: SUBMIT_LOCK_STALE_MS },
  ));
}

function submitOperationArgs(opts: { c?: string; d?: string }): string[] {
  const args = ["-c", opts.c ?? DEFAULT_CL];
  if (opts.d !== undefined) {
    args.push("-d", opts.d);
  }
  return args;
}

async function submitChangelistUnlocked(
  ctx: SdContext,
  cmdOpts: { c?: string; d?: string },
  perfStats?: SubmitPerfStats,
): Promise<ResultSet> {
  const cl = cmdOpts.c ?? DEFAULT_CL;
  const head = readHeadDirect(ctx.repoRoot);

  // An interrupted pull may have left a durable carry journal: the carried edit
  // was captured but not yet recorded, and the worktree may now look clean at the
  // rebased base. Refuse before anything else (even the empty-CL check) so submit
  // never finalizes the base over the user's in-flight work.
  assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "submitting");
  if (readMergeTransaction(ctx.workspaceDir, ctx.wtName)) {
    return finalizeMerge(ctx, cmdOpts, perfStats);
  }
  const active = readOwnershipOperation(ctx);
  if (active !== null) {
    const result = await withLock(ctx.workspaceDir, () => replayOwnershipSubmit(ctx, active, cl, submitOperationArgs(cmdOpts)));
    return submitSuccessResult(cl, result.newSha, result.files, true, result.cleanupError);
  }

  // On a named stream, HEAD is intentionally detached at the stream tip,
  // and submit advances refs/sd/streams/<stream> rather than the base branch.
  // A detached HEAD while the current stream is the base stream and no
  // attached branch is recorded is still refused.
  let streams = readStreams(ctx.workspaceDir, { wtName: ctx.wtName });
  if (streams.current[ctx.wtName] === undefined) {
    streams = await mutateStreams(ctx.workspaceDir, (s) => {
      if (s.current[ctx.wtName] === undefined) {
        s.current[ctx.wtName] = DEFAULT_STREAM;
      }
    });
  }
  const stream = currentStream(streams, ctx.wtName);
  const onStream = stream !== DEFAULT_STREAM;

  if (!head.ref && !onStream) {
    throw new SodaError({
      sdMessage: "soda: cannot submit on detached HEAD.",
      hint: "Check out a branch with 'git switch <branch>' first, or 'sd stream switch <name>'.",
    });
  }
  const targetRef = onStream ? `refs/sd/streams/${stream}` : head.ref!;

  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const ch = pending.changelists[cl];
  if (!ch || ch.files.length === 0) {
    const receipt = readOwnershipSubmitReceipt(ctx);
    if (receipt !== null && receipt.cl === cl && receipt.commit === head.sha &&
      JSON.stringify(receipt.args) === JSON.stringify(submitOperationArgs(cmdOpts))) {
      return submitSuccessResult(cl, receipt.commit, receipt.files, true, null);
    }
    const alreadySubmitted = alreadySubmittedFromSelfHeal(ctx, cl);
    if (alreadySubmitted) {
      if (perfStats) {
        perfStats.alreadySubmitted = true;
        perfStats.submittedFiles = 0;
      }
      return alreadySubmitted;
    }
    throw new SodaError({
      sdMessage: `soda: changelist ${cl} has no files to submit.`,
    });
  }

  assertDefaultSubmitDescription(cmdOpts, cl);
  const candidateDescription = cmdOpts.d ?? ch.description;
  const description = candidateDescription ?? `Submitted from soda CL ${cl}`;

  const result = await withLock(ctx.workspaceDir, async () => {
    // Re-read pending INSIDE the lock and derive the submit fileset from this
    // snapshot, not the pre-lock `ch` read above. The pre-lock read can be stale
    // if another command mutated pending while we waited for the lock. The
    // authoritative set of files this submit commits is whatever the CL holds at
    // lock time.
    const lockedPending = readPending(ctx.workspaceDir, ctx.wtName);
    const sourcePending = createHash("sha256").update(fs.readFileSync(pendingPath(ctx.workspaceDir, ctx.wtName))).digest("hex");
    const lockedCh = lockedPending.changelists[cl];
    if (!lockedCh || lockedCh.files.length === 0) {
      throw new SodaError({
        sdMessage: `soda: changelist ${cl} has no files to submit.`,
      });
    }

    // Fail all ghost opens in one shot before hashing or index work. Deletes
    // are allowed to be missing on disk; add/edit are not.
    assertNoMissingWorkspaceOpened(lockedCh.files);

    const lockedSubmitBlocked = Array.isArray(lockedCh.blocks)
      ? lockedCh.blocks.some((block) => block?.op === "submit")
      : false;
    if (lockedSubmitBlocked) {
      throw new SodaError({
        sdMessage: `soda: changelist ${cl} is blocked from submitting.`,
        hint: `Run 'sd change -a ${cl}' to unmark submit blocking for this changelist.`,
      });
    }

    const isNotSubmittable =
      (/* SAFETY: asserted as { protected?: boolean }. */ lockedCh as { protected?: boolean }).protected === true ||
      (/* SAFETY: asserted as { allowSubmit?: boolean }. */ lockedCh as { allowSubmit?: boolean }).allowSubmit === false ||
      (/* SAFETY: asserted as { submitAllowed?: boolean }. */ lockedCh as { submitAllowed?: boolean }).submitAllowed === false ||
      (/* SAFETY: asserted as { notSubmittable?: boolean }. */ lockedCh as { notSubmittable?: boolean }).notSubmittable === true ||
      (/* SAFETY: asserted as { submittable?: boolean }. */ lockedCh as { submittable?: boolean }).submittable === false;
    if (isNotSubmittable) {
      throw new SodaError({
        sdMessage: `soda: changelist ${cl} is marked not submittable.`,
        hint: `Run 'sd change -a ${cl}' to allow submit for this changelist.`,
      });
    }

    // Re-check the carry journal INSIDE the lock. The pre-lock check above is a
    // fast refusal, but a concurrent same-worktree pull could have written the
    // journal in the gap before we took this lock. The journal is written and
    // deleted under this same WORKSPACE lock, so re-checking here cannot race it.
    assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "submitting");

    // Refuse a second source of truth only for files this submit will commit.
    // Unrelated staged paths belong to the user and must remain untouched.
    // Read the worktree status once. This guard used to run a full-worktree
    // status per opened file, which made a large changelist submit O(N) status
    // scans and dominated its wall time.
    const stagedPaths = stagedIndexPaths(ctx.repoRoot);
    for (const file of lockedCh.files) {
      const rel = relRepoPath(file.workspacePath, ctx.repoRoot);
      assertPathNotStaged(file.depotPath, rel, stagedPaths);
    }

    // A carried conflict is unresolved work. Submitting a conflicted file would
    // either commit raw `<<<<<<<` marker text into history or, if the user hand
    // removed the markers without `sd resolve`, finalize the file while leaving
    // an orphaned conflict record behind. The conflict record (not the worktree
    // bytes) is the source of truth for "resolved", so refuse until `sd resolve`
    // clears it. The read MUST be inside this WORKSPACE lock and before the worktree
    // byte reads below, so a concurrent pull cannot materialize markers between
    // the gate check and the commit. This is the one gate that keeps marker text
    // out of history.
    const carried = readConflicts(ctx.workspaceDir, ctx.wtName).conflicts;
    if (carried.length > 0) {
      const conflictedPaths = new Set(carried.map((c) => c.path));
      const blocked = lockedCh.files
        .map((f) => depotToRepoRel(f.depotPath))
        .filter((rel) => conflictedPaths.has(rel));
      if (blocked.length > 0) {
        const many = blocked.length > 1;
        throw new SodaError({
          sdMessage: `soda: cannot submit; unresolved carried conflict in ${blocked.join(", ")}.`,
          hint:
            `Edit ${many ? "each file" : "the file"} to remove the <<<<<<< / ======= / >>>>>>> markers, ` +
            `then run 'sd resolve ${blocked[0]}'${many ? " for each path" : ""} to clear it, then re-run submit. ` +
            `'sd conflicts' lists every carried conflict.`,
        });
      }
    }

    assertResolvedChunkOwnership(ctx.repoRoot, lockedPending, lockedCh.files, cl);
    const selectedIndex = captureOwnershipIndex(ctx.repoRoot, lockedCh.files.map((file) => relRepoPath(file.workspacePath, ctx.repoRoot)));

    ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
    const idxPath = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
    if (fs.existsSync(idxPath)) {
      fs.rmSync(idxPath, { force: true });
    }

    const env = { ...process.env, GIT_INDEX_FILE: idxPath };

    // Seed scratch index from HEAD.
    if (head.sha) {
      const r = pal.index.readTree(head.sha, { cwd: ctx.repoRoot, env });
      if (r.status !== 0) {
        throw new Error(`read-tree failed: ${r.stderr}`);
      }
    }

    const indexInfoLines: string[] = [];
    const resolutions = new Map<string, OwnershipResolution>();
    const workDigests = new Map<string, string>();
    const deletionImages = new Map<string, Buffer | null>();

    interface FileRecord {
      depotPath: string;
      rel: string;
      action: "delete" | "edit" | "add";
      mode?: string;
      content?: Buffer;
      // True when the committed bytes equal the on-disk file, so the blob can be
      // hashed by the batched --stdin-paths path. Chunk-materialized content
      // differs from the worktree and must be hashed from its explicit buffer.
      wholeFile?: boolean;
      blob?: string;
    }
    const records: FileRecord[] = [];
    for (const f of lockedCh.files) {
      const rel = relRepoPath(f.workspacePath, ctx.repoRoot);
      if (f.action === "delete") {
        // --force-remove drops the entry from the index even when the file
        // is still on disk. Plain --remove only removes entries when the
        // file is already gone, which is not what sd delete wants here.
        const r = pal.index.updateIndexForceRemove(rel, { cwd: ctx.repoRoot, env });
        if (r.status !== 0) {
          throw new Error(`update-index --force-remove ${rel}: ${r.stderr}`);
        }
        deletionImages.set(rel, fs.existsSync(f.workspacePath) ? fs.readFileSync(f.workspacePath) : null);
        records.push({ depotPath: f.depotPath, rel, action: "delete" });
        continue;
      }
      assertNotSymlink(f.workspacePath, f.depotPath);
      if (lockedPending.ownership?.[f.depotPath] !== undefined) {
        const snapshot = readTextOwnershipSnapshot(ctx, f.depotPath);
        if (snapshot.input.pendingRevision !== sourcePending || snapshot.input.baseIdentity.commit !== head.sha) {
          throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: `Ownership source changed for ${rel}.` });
        }
        const resolution = resolveCheckpointOwnership(snapshot.input);
        resolutions.set(f.depotPath, resolution);
        const content = projectCheckpointOwnership(resolution, cl, "include");
        records.push({
          depotPath: f.depotPath,
          rel,
          action: /* SAFETY: asserted as "edit" | "add". */ f.action as "edit" | "add",
          mode: currentFileMode(f.workspacePath),
          content,
          wholeFile: content.equals(resolution.work),
        });
      } else {
        const digest = await ownershipWorkDigest(f.workspacePath);
        if (digest === null) {
          throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: `Workspace file disappeared: ${rel}.` });
        }
        workDigests.set(rel, digest);
        records.push({
          depotPath: f.depotPath,
          rel,
          action: /* SAFETY: asserted as "edit" | "add". */ f.action as "edit" | "add",
          mode: currentFileMode(f.workspacePath),
          wholeFile: true,
        });
      }
    }

    // Hash+write every whole-file blob in ONE `hash-object -w --stdin-paths`
    // spawn instead of one hash-object spawn per file. git re-reads each path
    // and applies the same per-path gitattributes as the --path form, so the
    // stored oid is identical.
    const batchRels = records.filter((r) => r.wholeFile).map((r) => r.rel);
    const batchOids = batchRels.length > 0 ? await hashObjectWriteBatchAsync(batchRels, ctx.repoRoot) : [];
    let batchIdx = 0;
    for (const r of records) {
      if (r.action === "delete") {
        continue;
      }
      // Chunk-materialized content differs from the on-disk file, so hash its
      // exact bytes directly rather than re-reading the file.
      r.blob = r.wholeFile ? batchOids[batchIdx++] : hashObjectForPath(/* SAFETY: asserted as Buffer. */ r.content as Buffer, ctx.repoRoot, r.rel);
    }

    // Stage every upsert into the scratch index in ONE `update-index
    // --index-info` write instead of one --cacheinfo spawn per file.
    for (const r of records) {
      if (r.action !== "delete") {
        indexInfoLines.push(`${r.mode} ${r.blob} 0\t${r.rel}`);
      }
    }
    if (indexInfoLines.length > 0) {
      const staged = pal.index.updateIndexInfo(`${indexInfoLines.join("\0")}\0`, { cwd: ctx.repoRoot, env, nul: true });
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

    const preparedFiles: OwnershipTransitionPreparation["files"] = [];
    for (const record of records) {
      const beforeOwners = Object.entries(lockedPending.changelists)
        .filter(([, changelist]) => changelist.files.some((file) => file.depotPath === record.depotPath)).map(([owner]) => owner);
      const beforeCheckpoint = lockedPending.ownership?.[record.depotPath] ?? null;
      const afterIndex = [];
      if (record.action !== "delete") {
        if (record.mode === undefined || record.blob === undefined) {
          throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: `Missing prepared Git entry for ${record.rel}.` });
        }
        afterIndex.push({ mode: record.mode, oid: record.blob, stage: 0 });
      }
      const beforeIndex = selectedIndex[record.rel];
      if (beforeIndex === undefined) {
        throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: `Missing prepared Git index for ${record.rel}.` });
      }
      const common = {
        path: record.rel, depotPath: record.depotPath, beforeCheckpoint, beforeOwners,
        index: { before: beforeIndex, after: afterIndex },
      };
      const resolution = resolutions.get(record.depotPath);
      if (resolution !== undefined) {
        if (record.blob === undefined) {
          throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: `Missing prepared blob for ${record.rel}.` });
        }
        const base = worktreeForm(ctx.repoRoot, record.rel, { blobSha: record.blob });
        const identity = { commit: newSha, blob: record.blob, digest: createHash("sha256").update(base).digest("hex") };
        let consumption = prepareOwnershipConsumption(resolution, cl, "submit", identity);
        if (!consumption.base.equals(base)) {
          throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: `Checkout filters changed the prepared image for ${record.rel}.` });
        }
        if (consumption.originalEvidence !== undefined) {
          const archive = await writeOwnershipEvidence(ctx, { [record.depotPath]: consumption.originalEvidence });
          consumption = prepareOwnershipConsumption(resolution, cl, "submit", identity, archive);
        }
        preparedFiles.push({
          ...common, afterCheckpoint: consumption.afterCheckpoint,
          afterOwners: consumption.afterCheckpoint === null ? [] : [...checkpointChangelists(consumption.afterCheckpoint)],
          workBefore: resolution.work,
        });
      } else if (record.action === "delete") {
        const before = deletionImages.get(record.rel) ?? null;
        preparedFiles.push({ ...common, afterCheckpoint: null, afterOwners: [], workBefore: before, write: { before, after: null } });
      } else {
        const digest = workDigests.get(record.rel);
        if (digest === undefined) {
          throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: `Missing prepared work image for ${record.rel}.` });
        }
        preparedFiles.push({ ...common, afterCheckpoint: null, afterOwners: [], workDigest: digest });
      }
    }
    const operationId = randomUUID();
    const args = submitOperationArgs(cmdOpts);
    const refs: OwnershipTransition["refs"] = [{ kind: "ref", name: targetRef, before: head.sha, after: newSha }];
    if (onStream) {
      refs.push({ kind: "detached-head", name: "HEAD", before: head.sha, after: newSha });
    }
    const transition = await stageOwnershipOperation(ctx, {
      operationId, command: "submit", args, sourcePending, stagedPending: ownershipPendingRevision(lockedPending),
      head: { sha: head.sha, ref: head.ref }, refs, files: preparedFiles,
    });
    return replayOwnershipSubmit(ctx, transition, cl, args);
  });

  const submittedAs = result.newSha;
  let cleanupError = result.cleanupError;
  try {
    // Update lastKnownHEAD so the next sd invocation doesn't flag our own
    // submit as drift.
    await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
      s.lastKnownHEAD = result.newSha;
      s.lastReconcileAt = new Date().toISOString();
    });
    // Mirror the new tip into the stream registry (the ref is the source of
    // truth; this keeps the cached tip in sync).
    if (onStream) {
      await mutateStreams(ctx.workspaceDir, (s) => {
        if (s.streams[stream]) {
          s.streams[stream].tip = result.newSha;
        }
      });
    }
  } catch (err) {
    cleanupError = err instanceof Error ? err.message : String(err);
  }
  if (cleanupError !== null) {
    warnPostCommitCleanup(result.newSha, cleanupError, "submitting");
  }

  if (perfStats) {
    perfStats.submittedFiles = result.files.length;
  }
  return submitSuccessResult(cl, submittedAs, result.files, false, cleanupError);
}

function warnPostCommitCleanup(commit: string, error: string, operation: "submitting" | "merging"): void {
  process.stderr.write(`soda: warning: post-commit cleanup failed after ${operation} ${commit}: ${error}\n`);
}

async function replayOwnershipSubmit(
  ctx: SdContext,
  transition: OwnershipTransition,
  cl: string,
  args: string[],
): Promise<{ newSha: string; files: string[]; cleanupError: string | null }> {
  const target = transition.refs.find((ref) => ref.kind === "ref" && ref.after !== null);
  if (target === undefined || target.after === null) {
    throw new SodaError({ code: "OWNERSHIP_RECOVERY_REQUIRED", sdMessage: "Recorded submit has no commit ref." });
  }
  const newSha = target.after;
  const files = transition.files.map((file) => file.depotPath);
  try {
    await resumeOwnershipOperation(ctx, {
      operationId: transition.operationId, command: "submit", args,
    }, async (recorded) => {
      await awaitBarrier(ctx.workspaceDir, "submit-barrier");
      await refreshOwnershipIndexWithRetry(ctx.repoRoot, recorded.files);
      writeOwnershipSubmitReceipt(ctx, {
        version: 1, operationId: recorded.operationId, cl, args, commit: newSha, files,
      });
    });
    return { newSha, files, cleanupError: null };
  } catch (error) {
    const current = resolveRefViaFs(ctx.repoRoot, target.name) ?? revParse(target.name, ctx.repoRoot);
    if (current !== newSha) {
      throw error;
    }
    return { newSha, files, cleanupError: error instanceof Error ? error.message : String(error) };
  }
}

function alreadySubmittedFromSelfHeal(ctx: SdContext, cl: string): ResultSet | null {
  if (!ctx.staleOpenedRepair.removed.some((entry) => entry.clName === cl)) {
    return null;
  }
  const head = readHeadDirect(ctx.repoRoot).sha;
  if (!head) {
    return null;
  }
  return submitSuccessResult(cl, head, [], true, null);
}

function submitSuccessResult(
  cl: string,
  submittedAs: string,
  files: string[],
  alreadySubmitted: boolean,
  cleanupError: string | null,
): ResultSet {
  const fields: ResultField[] = [
    { tag: "submittedChange", value: submittedAs },
    { tag: "commit", value: submittedAs },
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
    `Submitting change ${cl}.\nLocking ${files.length} file(s).` +
          files.map((f) => `\n${f}#head - submitted`).join("") +
          `\nChange ${cl} submitted as ${submittedAs}.`,
  );
  return rs;
}

function relRepoPath(absPath: string, repoRoot: string): string {
  return path.relative(repoRoot, absPath).split("\\").join("/");
}

function isRealDefaultSubmitDescription(description: string | undefined): boolean {
  const trimmed = description?.trim();
  return trimmed !== undefined && trimmed.length > 0 && trimmed.toLowerCase() !== DEFAULT_CL;
}

function assertDefaultSubmitDescription(cmdOpts: { c?: string; d?: string }, cl: string): void {
  const rejectsDefaultDescription = cmdOpts.d !== undefined && !isRealDefaultSubmitDescription(cmdOpts.d);
  const rejectsMissingExplicitDefaultDescription = cmdOpts.c === DEFAULT_CL && cmdOpts.d === undefined;
  if (cl === DEFAULT_CL && (rejectsDefaultDescription || rejectsMissingExplicitDefaultDescription)) {
    throw new SodaError({
      sdMessage: "soda: submitting the default changelist requires a real description.",
      hint: "Run 'sd submit -d <description>'.",
    });
  }
}

function currentFileMode(absPath: string): string {
  try {
    const st = fs.statSync(absPath);
    // Executable bit?
    if ((st.mode & 0o111) !== 0 && process.platform !== "win32") {
      return "100755";
    }
  } catch {
    // fall through
  }
  return "100644";
}

function mergeDescription(t: MergeTransaction): string {
  if (t.remote) {
    return `Merge ${t.remote.name}/${t.remote.branch} into stream`;
  }
  return `Merge ${t.incomingCommit} into stream`;
}

/**
 * True when a commit fully consumed a path: the worktree content equals the
 * committed blob (or both are absent). Used by merge finalize to keep a path the
 * user re-opened with new work, instead of pruning it from pending.
 */
function isPathConsumedByCommit(repoRoot: string, commit: string, rel: string): boolean {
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
  // Full tree-entry identity: a mode-only (exec bit) change is new work too, so
  // it must not be treated as consumed and pruned.
  return hashObjectForPathNoWrite(fs.readFileSync(abs), repoRoot, rel) === commitBlob && currentFileMode(abs) === commitMode;
}

/**
 * Resolve the consumed-vs-kept inputs for every merged path up front, then
 * answer each path from memory.
 *
 * The per-path probe spawns one `ls-tree` plus one `hash-object` per path, so a
 * merge carrying thousands of paths spent nearly all of its wall time creating
 * processes rather than doing work. Batch reads keep the spawn count flat as the
 * union grows.
 *
 * INVARIANT: a batch read that fails or rejects a path falls back to the
 * per-path probe. Treating an unreadable tree entry as absent would prune
 * pending work the merge never consumed, which silently discards user work.
 */
function buildConsumedProbe(repoRoot: string, commit: string, paths: string[]): (rel: string) => boolean {
  const perPath = (rel: string): boolean => isPathConsumedByCommit(repoRoot, commit, rel);
  if (paths.length === 0) {
    return perPath;
  }

  const ls = pal.commit.lsTreeInfoZ(commit, paths, repoRoot);
  if (ls.status !== 0) {
    return perPath;
  }
  const treeEntries = new Map<string, { mode: string; oid: string }>();
  for (const entry of ls.stdout.split("\0")) {
    if (!entry) {
      continue;
    }
    const tab = entry.indexOf("\t");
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
  // Only a path in both the worktree and the commit tree needs its bytes
  // hashed; every other case decides on presence alone.
  const needsHash = paths.filter((rel) => present.has(rel) && treeEntries.has(rel));
  const worktreeOids = new Map<string, string>();
  if (needsHash.length > 0) {
    try {
      const oids = hashObjectNoWriteBatch(needsHash, repoRoot);
      for (let i = 0; i < needsHash.length; i += 1) {
        worktreeOids.set(needsHash[i], oids[i]);
      }
    } catch {
      // A path the newline-delimited batch form cannot express still has to be
      // answered correctly, so the whole union falls back rather than skipping.
      return perPath;
    }
  }

  return (rel: string): boolean => {
    const found = treeEntries.get(rel);
    if (!present.has(rel)) {
      return found === undefined;
    }
    if (found === undefined) {
      return false;
    }
    const worktreeOid = worktreeOids.get(rel);
    if (worktreeOid === undefined) {
      return perPath(rel);
    }
    return worktreeOid === found.oid && currentFileMode(path.join(repoRoot, rel)) === found.mode;
  };
}

/**
 * Finalize a pending merge transaction as a correct 2-parent commit. Refuses
 * while any conflict record remains, compare-and-swaps the local target ref so a
 * concurrent submit can never silently clobber, then builds the merge tree from
 * the durable recorded partial tree, overlaying the resolved bytes for the paths
 * that conflicted.
 *
 * The merge commit carries BOTH merging tips as parents (current + incoming), so
 * the merged parent is never dropped. The transaction is deleted only after the
 * commit is durable.
 *
 * Finalize stays offline: the merge is built over the incoming tip recorded at
 * pull time, so it is always a valid 2-parent commit. Validation against the live
 * remote is the job of `sd push` at publish time, which already refuses to
 * publish over a moved remote.
 */
export async function finalizeMerge(
  ctx: SdContext,
  cmdOpts: { c?: string; d?: string } | undefined,
  perfStats?: SubmitPerfStats,
): Promise<ResultSet> {
  const result = await withLock(ctx.workspaceDir, async () => {
    // Re-read inside the lock: a concurrent same-worktree submit could have
    // finalized first.
    assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "finalizing a merge");
    const t = readMergeTransaction(ctx.workspaceDir, ctx.wtName);
    if (!t) {
      throw new SodaError({ sdMessage: "soda: the pending merge was already finalized." });
    }
    if (!fs.existsSync(pendingPath(ctx.workspaceDir, ctx.wtName))) {
      await mutatePending(ctx.workspaceDir, ctx.wtName, () => {});
    }
    const union = unionChangedPaths(ctx.repoRoot, t.base, t.currentCommit, t.incomingCommit);
    const active = readOwnershipOperation(ctx);
    if (active !== null) {
      if (t.ownershipFinalization?.operationId !== active.operationId ||
        t.ownershipFinalization.commit !== active.refs.find((ref) => ref.name === t.targetRef)?.after) {
        throw new SodaError({ code: "OWNERSHIP_RECOVERY_REQUIRED", sdMessage: "The pending operation does not belong to this merge." });
      }
      const replayed = await replayOwnershipSubmit(ctx, active, DEFAULT_CL,
        cmdOpts === undefined ? active.args : submitOperationArgs(cmdOpts));
      return { ...replayed, union, txn: t };
    }
    if (t.ownershipFinalization !== undefined) {
      const receipt = readOwnershipSubmitReceipt(ctx);
      const tip = resolveRefViaFs(ctx.repoRoot, t.targetRef) ?? revParse(t.targetRef, ctx.repoRoot);
      if (tip === t.ownershipFinalization.commit && receipt?.operationId === t.ownershipFinalization.operationId &&
        receipt.commit === tip && readHeadDirect(ctx.repoRoot).sha === tip) {
        return { newSha: tip, union, txn: t, cleanupError: null };
      }
    }

    // Resolve-before-submit: a single unresolved conflict blocks the whole merge.
    const carried = readConflicts(ctx.workspaceDir, ctx.wtName).conflicts;
    if (carried.length > 0) {
      const paths = carried.map((c) => c.path).join(", ");
      throw new SodaError({
        sdMessage: `soda: cannot submit; ${carried.length} unresolved conflict(s) in the pending merge: ${paths}.`,
        hint:
          `Resolve each with 'sd resolve <file> -a <ref>' (or edit it and run 'sd resolve <file>'), ` +
          `then submit. 'sd conflicts' lists every unresolved path.`,
      });
    }

    // The merge is built over the incoming tip recorded at pull time, so it is a
    // valid 2-parent commit regardless of where the remote has since moved. The
    // remote compare-and-swap belongs to `sd push` (it already refuses to publish
    // over a moved remote); finalize stays offline and never traps the user with a
    // refusal they cannot clear without re-pulling.

    // CAS the local target: the stream tip must still be the side we merged, so a
    // concurrent submit on the same stream can never be silently clobbered.
    const curTip = resolveRefViaFs(ctx.repoRoot, t.targetRef) ?? revParse(t.targetRef, ctx.repoRoot);
    if (curTip !== t.currentCommit) {
      throw new SodaError({
        sdMessage: `soda: ${t.targetRef} moved during the merge (now ${curTip ?? "missing"}; was ${t.currentCommit}).`,
        hint: "Re-run 'sd pull' to rebuild the merge, then submit.",
      });
    }

    // Build the merged tree from the DURABLE partial tree recorded at merge time
    // (clean paths already combined), then overlay only the resolved bytes for the
    // paths that conflicted. Seeding from the recorded tree rather than rebuilding
    // from the worktree means a crash between the transaction write and the
    // worktree flush, or a mode-only change, can never finalize the wrong content.
    //
    // Clean finish/pull (no remaining conflict paths): partialTree is already the
    // final tree OID from mergeCommits/buildTree. Re-staging it through a scratch
    // index (read-tree + write-tree) is a pure identity transform and costs two
    // git spawns on every clean merge — skip it.
    ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
    const conflictPaths = t.conflictPaths.filter(
      (entry): entry is string => isRuntimeString(entry) && entry.length > 0,
    );
    // The full set of paths the merge touched, for pending cleanup and the user
    // index refresh below.
    let tree: string;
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
          const r = pal.index.updateIndexForceRemovePathspec(rel, { cwd: ctx.repoRoot, env });
          if (r.status !== 0) {
            throw new Error(`update-index --force-remove ${rel}: ${r.stderr}`);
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
    assertDefaultSubmitDescription(cmdOpts ?? {}, DEFAULT_CL);
    const description = cmdOpts?.d ?? mergeDescription(t);
    const ct = pal.commit.commitTree(resolver.gitConfigArgs(), tree, description, [t.currentCommit, t.incomingCommit], { cwd: ctx.repoRoot });
    if (ct.status !== 0) {
      throw new Error(`commit-tree: ${ct.stderr}`);
    }
    const newSha = ct.stdout.trim();
    const pendingFile = pendingPath(ctx.workspaceDir, ctx.wtName);
    const sourcePending = createHash("sha256").update(fs.readFileSync(pendingFile)).digest("hex");
    const pending = readPending(ctx.workspaceDir, ctx.wtName);
    const head = readHeadDirect(ctx.repoRoot);
    const selectedIndex = captureOwnershipIndex(ctx.repoRoot, union);
    const treeResult = pal.commit.lsTreeInfoZ(newSha, union, ctx.repoRoot);
    if (treeResult.status !== 0) {
      throw new Error(`ls-tree: ${treeResult.stderr}`);
    }
    const entries = new Map(treeResult.stdout.split("\0").filter(Boolean).map((entry) => {
      const match = /^(\d+) \w+ ([0-9a-f]+)\t([\s\S]+)$/.exec(entry);
      if (match === null) {
        throw new Error(`Invalid merge tree entry: ${entry}`);
      }
      return [match[3]!, { mode: match[1]!, oid: match[2]!, stage: 0 }] as const;
    }));
    const probePaths = union.filter((rel) => Object.values(pending.changelists).some((cl) =>
      cl.files.some((file) => depotToRepoRel(file.depotPath) === rel)));
    const workDigests = new Map<string, string | null>();
    for (const rel of union) {
      workDigests.set(rel, await ownershipWorkDigest(path.join(ctx.repoRoot, rel), true));
    }
    const isConsumed = buildConsumedProbe(ctx.repoRoot, newSha, probePaths);
    const files: OwnershipTransitionPreparation["files"] = [];
    for (const rel of union) {
      const depotPath = `//depot/${rel}`;
      const beforeCheckpoint = pending.ownership?.[depotPath] ?? null;
      const beforeOwners = Object.entries(pending.changelists).filter(([, cl]) =>
        cl.files.some((file) => file.depotPath === depotPath)).map(([name]) => name);
      let afterCheckpoint = beforeCheckpoint;
      let afterOwners = isConsumed(rel) ? [] : beforeOwners;
      if (afterOwners.length === 0) {
        afterCheckpoint = null;
      } else if (beforeCheckpoint !== null) {
        const blob = lookupBlobAt(newSha, rel, ctx.repoRoot);
        const work = readOwnershipWorkImage(ctx, rel);
        if ((work === null ? null : createHash("sha256").update(work).digest("hex")) !== workDigests.get(rel)) {
          throw new SodaError({ code: "OWNERSHIP_CHANGED", sdMessage: `Work changed while preparing merge ownership for ${rel}.` });
        }
        if (blob !== null && work !== null) {
          const base = worktreeForm(ctx.repoRoot, rel, { blobSha: blob });
          const resolution = resolveCheckpointOwnership({
            path: rel, depotPath, pendingRevision: ownershipPendingRevision(pending), basis: beforeCheckpoint,
            baseIdentity: { commit: newSha, blob, digest: createHash("sha256").update(base).digest("hex") }, base, work,
          });
          if (resolution.status === "resolved") {
            afterCheckpoint = resolution.nextCheckpoint;
            afterOwners = afterCheckpoint === null ? [] : [...checkpointChangelists(afterCheckpoint)];
          }
        }
      }
      const entry = entries.get(rel);
      files.push({
        path: rel, depotPath, beforeCheckpoint, afterCheckpoint, beforeOwners, afterOwners,
        workDigest: workDigests.get(rel)!,
        index: { before: selectedIndex[rel]!, after: entry === undefined ? [] : [entry] },
      });
    }
    const operationId = randomUUID();
    const recorded = { ...t, ownershipFinalization: { operationId, commit: newSha } };
    writeMergeTransactionDirect(ctx.workspaceDir, ctx.wtName, recorded);
    const refs: OwnershipTransition["refs"] = [{ kind: "ref", name: t.targetRef, before: t.currentCommit, after: newSha }];
    if (head.ref !== t.targetRef) {
      refs.push({ kind: "detached-head", name: "HEAD", before: t.currentCommit, after: newSha });
    }
    const args = submitOperationArgs(cmdOpts ?? {});
    const transition = await stageOwnershipOperation(ctx, {
      operationId, command: "submit", args, sourcePending, stagedPending: ownershipPendingRevision(pending),
      head: { sha: head.sha, ref: head.ref }, refs, files,
    });
    const replayed = await replayOwnershipSubmit(ctx, transition, DEFAULT_CL, args);
    return { ...replayed, union, txn: recorded };
  });

  if (perfStats) {
    perfStats.submittedFiles = result.union.length;
  }
  let cleanupError = result.cleanupError;
  if (cleanupError === null) {
    try {
      if (result.txn.origin === "sidequest-refresh") {
        const { completeSidequestRefreshAfterMerge } = await import("./sidequest.js");
        await completeSidequestRefreshAfterMerge(ctx, result.txn);
      }
      await mutateState(ctx.workspaceDir, ctx.wtName, (s) => {
        s.lastKnownHEAD = result.newSha;
        s.lastReconcileAt = new Date().toISOString();
      });
      // The transaction's target, not the current selection, owns the cached tip.
      const targetStream = result.txn.targetRef.match(/^refs\/sd\/streams\/(.+)$/)?.[1];
      if (targetStream) {
        await mutateStreams(ctx.workspaceDir, (s) => {
          if (s.streams[targetStream]) {
            s.streams[targetStream].tip = result.newSha;
          }
        });
      }
      await withLock(ctx.workspaceDir, async () => {
        const current = readMergeTransaction(ctx.workspaceDir, ctx.wtName);
        if (current?.id !== result.txn.id ||
          current.ownershipFinalization?.operationId !== result.txn.ownershipFinalization?.operationId) {
          throw new SodaError({ code: "OWNERSHIP_RECOVERY_REQUIRED", sdMessage: "Merge custody changed before final cleanup." });
        }
        deleteMergeTransaction(ctx.workspaceDir, ctx.wtName);
      });
    } catch (error) {
      cleanupError = error instanceof Error ? error.message : String(error);
    }
  }
  if (cleanupError !== null) {
    warnPostCommitCleanup(result.newSha, cleanupError, "merging");
    if (cmdOpts === undefined) {
      throw new SodaError({
        code: "OWNERSHIP_RECOVERY_REQUIRED",
        sdMessage: `Merge ${result.newSha} is committed but ownership cleanup is incomplete.`,
        hint: "Keep the pending merge and work intact. Retry the same continue command before publishing.",
        detail: { code: "OWNERSHIP_RECOVERY_REQUIRED", commit: result.newSha, cleanupError },
      });
    }
  }

  const rs = new ResultSet("submit");
  rs.addRecord(
    [
      { tag: "status", value: "merged" },
      { tag: "commit", value: result.newSha },
      { tag: "parents", value: `${result.txn.currentCommit},${result.txn.incomingCommit}` },
      { tag: "target", value: result.txn.targetRef },
      ...(cleanupError === null ? [] : [{ tag: "cleanupError", value: cleanupError }]),
    ],
    `Finalized merge as a 2-parent commit ${result.newSha}.`,
  );
  return rs;
}
