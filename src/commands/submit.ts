import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet, type ResultField } from "../domain/ResultSet.js";
import { assertNotSymlink, depotToRepoRel, runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { mutatePending, mutateState, readPending, pruneEmptyNamedChangelists } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { readMergeTransaction, deleteMergeTransaction } from "../workspace/mergeTransaction.js";
import { unionChangedPaths } from "../merge/mergeCommits.js";
import { assertNoCarryJournal } from "../workspace/carryJournal.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import { pal } from "../git/pal.js";
import { hashObjectForPath, hashObjectForPathNoWrite, hashObjectNoWriteBatch, hashObjectWriteBatchAsync, lookupBlobsAtBatch, revParse } from "../git/plumbing.js";
import { resolveRefViaFs } from "../git/head.js";
import { ConfigResolver } from "../config/resolver.js";
import { updateRefCas } from "../git/refs.js";
import { readHeadDirect } from "../git/head.js";
import { refreshUserIndexFromCommit } from "../git/indexRefresh.js";
import { readHeadWorktreeForm } from "../chunks/reconstruct.js";
import { worktreeForm } from "../git/materialize.js";
import { materializeWithOwnership, dropAssignments } from "../chunks/ownership.js";
import { DEFAULT_CL, DEFAULT_STREAM } from "../domain/types.js";
import { scratchIndexPath, ensureRepoLayout, submitAtomicDir } from "../workspace/paths.js";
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
    });
  };
}

export async function submitChangelist(
  ctx: SdContext,
  cmdOpts: { c?: string; d?: string },
  perfStats?: SubmitPerfStats,
): Promise<ResultSet> {
  return withLock(
    submitAtomicDir(ctx.workspaceDir, ctx.wtName),
    async () => submitChangelistUnlocked(ctx, cmdOpts, perfStats),
    { stale: SUBMIT_LOCK_STALE_MS },
  );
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

  // An open merge transaction means a stream<->remote-branch divergence is
  // mid-resolution. Submit finalizes it as a 2-parent merge commit rather than
  // committing the changelist normally, so the merged parent is never dropped.
  // This takes precedence over the changelist flow below.
  if (readMergeTransaction(ctx.workspaceDir, ctx.wtName)) {
    return finalizeMerge(ctx, cmdOpts, perfStats);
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

    const submittedDepotFiles: string[] = [];
    interface CommittedEntry {
      rel: string;
      action: "delete" | "edit" | "add";
      blob?: string;
      mode?: string;
    }
    const committedEntries: CommittedEntry[] = [];
    const indexInfoLines: string[] = [];
    // Prefetch HEAD blobs for every text edit in one ls-tree + one cat-file
    // batch instead of a `git show HEAD:<path>` spawn per file (readHeadBlob).
    // Only files with chunk ownership need their HEAD blob prefetched.
    // materializeWithOwnership rebuilds this CL's bytes from HEAD plus the owned
    // chunks; a file with no ownership is committed whole from the worktree, so
    // reading and diffing its HEAD blob produces byte-identical output while
    // holding the whole blob in memory. On a large no-split changelist that
    // prefetch alone read gigabytes and exhausted the heap. The per-file loop
    // below relies on headBlobs holding a blob only for owned files.
    const headBlobRels = lockedCh.files
      .filter(
        (f) =>
          f.action === "edit" &&
          f.type === "text" &&
          (lockedPending.chunkOwnership?.[f.depotPath]?.length ?? 0) > 0,
      )
      .map((f) => relRepoPath(f.workspacePath, ctx.repoRoot));
    // The pre-image must be in the same form as the worktree bytes it is
    // reassembled with, and as the line ranges recorded in chunk ownership.
    // Raw blob bytes are in git's clean form, so on a repo with autocrlf, LFS,
    // or a custom smudge filter they disagree with both, and the synthesized
    // content silently drops the edit. Shas come from one batched lookup so the
    // filtered read is paid only for files that actually carry ownership.
    const headBlobShas = head.sha && headBlobRels.length > 0
      ? lookupBlobsAtBatch(head.sha, headBlobRels, ctx.repoRoot)
      : new Map<string, string | null>();
    const headBlobs = new Map<string, Buffer | null>();
    for (const [rel, sha] of headBlobShas) {
      headBlobs.set(rel, sha === null ? null : worktreeForm(ctx.repoRoot, rel, { blobSha: sha }));
    }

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
        // sd also unlinks the file from the workspace at submit time.
        if (fs.existsSync(f.workspacePath)) {
          fs.rmSync(f.workspacePath, { force: true });
        }
        records.push({ depotPath: f.depotPath, rel, action: "delete" });
        continue;
      }
      assertNotSymlink(f.workspacePath, f.depotPath);
      // headBlobs holds a blob only for a text edit that has chunk ownership.
      // A null here means the file is committed whole, so its bytes never need
      // to be read: git re-reads the path when it hashes the whole-file blob,
      // and materializeWithOwnership would return the worktree bytes unchanged.
      const headBytes = f.action === "edit" && f.type === "text" ? headBlobs.get(rel) ?? null : null;
      if (headBytes !== null) {
        const worktreeBytes: Buffer = fs.readFileSync(f.workspacePath);
        const assignments = lockedPending.chunkOwnership?.[f.depotPath] ?? [];
        // Unassigned chunks belong to the file's home: the submitting CL when
        // the file is whole-file here, default when it is split.
        const fallback = assignments.length > 0 ? DEFAULT_CL : cl;
        // Commit the bytes THIS changelist contributes: HEAD plus only this
        // CL's chunks.
        const content = materializeWithOwnership(headBytes, worktreeBytes, assignments, cl, fallback);
        records.push({
          depotPath: f.depotPath,
          rel,
          action: /* SAFETY: asserted as "edit" | "add". */ f.action as "edit" | "add",
          mode: currentFileMode(f.workspacePath),
          content,
          wholeFile: content === worktreeBytes || content.equals(worktreeBytes),
        });
      } else {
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
        indexInfoLines.push(`${r.mode} ${r.blob}\t${r.rel}`);
      }
      committedEntries.push(
        r.action === "delete"
          ? { rel: r.rel, action: "delete" }
          : { rel: r.rel, action: r.action, blob: r.blob, mode: r.mode },
      );
      submittedDepotFiles.push(r.depotPath);
    }
    if (indexInfoLines.length > 0) {
      const staged = pal.index.updateIndexInfo(`${indexInfoLines.join("\n")}\n`, { cwd: ctx.repoRoot, env });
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

    // CAS update-ref. If the target advanced under us, this fails — user
    // must sync and retry.
    const curHeadOnRef = resolveRefViaFs(ctx.repoRoot, targetRef) ?? revParse(targetRef, ctx.repoRoot);
    if (curHeadOnRef !== head.sha) {
      throw new SodaError({
        sdMessage: `soda: ${targetLabel} moved during submit (now ${curHeadOnRef}; was ${head.sha}). Sync and try again.`,
      });
    }
    updateRefCas(targetRef, newSha, head.sha, ctx.repoRoot);

    // On a named stream HEAD is detached, so advancing the stream ref does
    // not move HEAD. Repoint the detached HEAD at the new commit so the
    // worktree stays on the stream tip.
    if (onStream) {
      const mv = pal.refs.updateRefNoDeref("HEAD", newSha, ctx.repoRoot);
      if (mv.status !== 0) {
        throw new Error(`failed to advance detached HEAD: ${mv.stderr}`);
      }
    }

    // Refresh .git/index for the submitted paths ONLY, so that the user's
    // independently staged changes survive. `git read-tree --reset newSha`
    // (the old approach) overwrites the whole index and would clobber anything
    // the user staged via `git add` outside soda's view. The same helper backs
    // merge finalize, so the two paths cannot drift.
    await refreshUserIndexFromCommit(ctx.repoRoot, newSha, committedEntries.map((e) => e.rel));

    return { newSha, files: submittedDepotFiles };
  });

  // Workspace updates happen AFTER the outer repoDir lock is released to
  // avoid nested locking. The git commit is already durable; if a
  // workspace update fails the user can re-run with a manual fix.
  // The submitted change's identity is its commit sha — no CL number is
  // minted or recorded. Submitting the default CL therefore reports the
  // new commit sha directly, matching git semantics.
  const submittedAs = result.newSha;
  // Deterministic test seam: a test can freeze submit here, between the durable
  // commit and the pending cleanup, to drive a concurrent `sd assign` and prove
  // the cleanup prunes the submitted file from wherever it now lives. Inert in
  // normal use (no sentinel).
  await awaitBarrier(ctx.workspaceDir, "submit-barrier");
  // Path-specific cleanup. The submitted entries are removed from the source CL.
  // For every OTHER changelist, a submitted path is pruned only if it is now
  // STALE — its worktree content equals HEAD, i.e. the submit fully consumed it
  // (whole file, or a split file all of whose chunks were owned by the source
  // CL). A path that still differs from HEAD is left alone: it is either a split
  // file's sibling chunks or new pending work edited after the commit. This is
  // what keeps a concurrent `sd assign` from leaving the file ghost-opened while
  // never deleting genuinely-new work. Never `c.files = []`.
  const submittedSet = new Set(result.files);
  let cleanupError: string | null = null;
  try {
    await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
      const now = new Date().toISOString();
      for (const [clName, c] of Object.entries(state.changelists)) {
        const kept: typeof c.files = [];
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
      // Prune this CL's chunk assignments for the submitted files. Their chunks
      // are now in HEAD; a lingering assignment could otherwise mis-bind a future
      // identical change.
      for (const depotPath of submittedSet) {
        dropAssignments(state.chunkOwnership, depotPath, cl);
      }
      pruneEmptyNamedChangelists(state);
    });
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
    process.stderr.write(
      `soda: warning: post-commit cleanup failed after submitting ${result.newSha}: ${cleanupError}\n`,
    );
  }

  if (perfStats) {
    perfStats.submittedFiles = result.files.length;
  }
  return submitSuccessResult(cl, submittedAs, result.files, false, cleanupError);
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

/**
 * True when a submitted path is now fully reflected in HEAD: its worktree
 * content equals HEAD (or both are absent for a delete). Such a pending entry is
 * stale and safe to prune from a non-source changelist. A path that still
 * differs from HEAD is NOT consumed: it is a split file's sibling chunks or new
 * work edited after the commit, so it must be kept.
 */
function isConsumedBySubmit(repoRoot: string, absPath: string): boolean {
  const rel = relRepoPath(absPath, repoRoot);
  const headBytes = readHeadWorktreeForm(repoRoot, rel);
  if (!fs.existsSync(absPath)) {
    return headBytes === null;
  }
  return headBytes !== null && fs.readFileSync(absPath).equals(headBytes);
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
  cmdOpts: { c?: string; d?: string },
  perfStats?: SubmitPerfStats,
): Promise<ResultSet> {
  const result = await withLock(ctx.workspaceDir, async () => {
    // Re-read inside the lock: a concurrent same-worktree submit could have
    // finalized first.
    const t = readMergeTransaction(ctx.workspaceDir, ctx.wtName);
    if (!t) {
      throw new SodaError({ sdMessage: "soda: the pending merge was already finalized." });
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
    const union = unionChangedPaths(ctx.repoRoot, t.base, t.currentCommit, t.incomingCommit);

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
    assertDefaultSubmitDescription(cmdOpts, DEFAULT_CL);
    const description = cmdOpts.d ?? mergeDescription(t);
    const ct = pal.commit.commitTree(resolver.gitConfigArgs(), tree, description, [t.currentCommit, t.incomingCommit], { cwd: ctx.repoRoot });
    if (ct.status !== 0) {
      throw new Error(`commit-tree: ${ct.stderr}`);
    }
    const newSha = ct.stdout.trim();

    updateRefCas(t.targetRef, newSha, t.currentCommit, ctx.repoRoot);
    // HEAD handling depends on whether the target is this worktree's attached
    // branch. For a named stream the worktree HEAD is DETACHED at the stream tip,
    // so repoint it at the merge commit. For an attached branch target (a
    // sidequest finishing into the default branch), HEAD is a symref to the
    // branch we just advanced via CAS, so it already resolves to the merge
    // commit; repointing it with --no-deref here would silently detach it.
    const head = readHeadDirect(ctx.repoRoot);
    if (head.ref !== t.targetRef) {
      const mv = pal.refs.updateRefNoDeref("HEAD", newSha, ctx.repoRoot);
      if (mv.status !== 0) {
        throw new Error(`failed to advance detached HEAD: ${mv.stderr}`);
      }
    }

    if (t.origin === "sidequest-refresh") {
      const { completeSidequestRefreshAfterMerge } = await import("./sidequest.js");
      await completeSidequestRefreshAfterMerge(ctx, t);
    }

    // The merge is durable; drop the transaction.
    deleteMergeTransaction(ctx.workspaceDir, ctx.wtName);

    // Refresh the user's real .git/index for the merged paths so `git status` is
    // clean after the merge, mirroring normal submit. Only the merged paths are
    // touched, so independently staged work outside the merge survives.
    await refreshUserIndexFromCommit(ctx.repoRoot, newSha, union);
    return { newSha, union, txn: t };
  });

  // The merged paths are now in HEAD. Prune a path from pending only if the merge
  // commit fully consumed it (the worktree now equals the committed content). A
  // path the user re-opened with new work before finalize still differs from the
  // merge commit, so it stays opened and is never silently dropped, matching
  // normal submit's consumed-vs-kept rule.
  const unionSet = new Set(result.union);
  if (perfStats) {
    perfStats.submittedFiles = result.union.length;
  }
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const now = new Date().toISOString();
    // Decide consumed-vs-kept for exactly the merged paths pending work
    // references. Probing the whole union instead would read files no changelist
    // asks about, and would spawn git even when the merge touched no pending
    // entry at all.
    const probePaths = new Set<string>();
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
      const kept: typeof c.files = [];
      for (const f of c.files) {
        const rel = depotToRepoRel(f.depotPath);
        if (!rel) {
          kept.push(f);
          continue;
        }
        const consumed = unionSet.has(rel) && isConsumed(rel);
        if (consumed) {
          // The file's chunks are now in HEAD; drop its assignments so a lingering
          // ownership cannot mis-bind a future identical change, matching submit.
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
    s.lastReconcileAt = new Date().toISOString();
  });
  // Mirror the new tip into the registry for the stream the TRANSACTION targeted,
  // not whatever stream is current now: the cached tip must track the ref the
  // merge actually advanced.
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
      { tag: "target", value: result.txn.targetRef },
    ],
    `Finalized merge as a 2-parent commit ${result.newSha}.`,
  );
  return rs;
}
