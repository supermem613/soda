import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet, type ResultField } from "../domain/ResultSet.js";
import { assertNotSymlink, depotToRepoRel, runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { mutatePending, mutateState, readPending } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { readMergeTransaction, deleteMergeTransaction } from "../workspace/mergeTransaction.js";
import { unionChangedPaths } from "../merge/mergeCommits.js";
import { assertNoCarryJournal } from "../workspace/carryJournal.js";
import { readStreams, currentStream, mutateStreams } from "../workspace/streams.js";
import { pal } from "../git/pal.js";
import { hashObjectForPath, hashObjectForPathNoWrite, hashObjectWriteBatch, readBlobsAtBatch, revParse } from "../git/plumbing.js";
import { ConfigResolver } from "../config/resolver.js";
import { updateRefCas } from "../git/refs.js";
import { readHeadDirect } from "../git/head.js";
import { readHeadBlob } from "../chunks/reconstruct.js";
import { materializeWithOwnership, dropAssignments, dropAllAssignmentsForCl } from "../chunks/ownership.js";
import { DEFAULT_CL, DEFAULT_STREAM } from "../domain/types.js";
import { scratchIndexPath, ensureRepoLayout, submitAtomicDir } from "../workspace/paths.js";
import { withLock } from "../workspace/locks.js";
import { awaitBarrier } from "../workspace/testBarrier.js";
import type { SdGlobalOpts } from "../domain/types.js";
import type { SdContext } from "../context.js";
import type { MergeTransaction } from "../domain/types.js";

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
    return runCommand("submit", globals, async (ctx) => submitChangelist(ctx, cmdOpts));
  };
}

export async function submitChangelist(ctx: SdContext, cmdOpts: { c?: string; d?: string }): Promise<ResultSet> {
  return withLock(submitAtomicDir(ctx.workspaceDir, ctx.wtName), async () =>
    submitChangelistUnlocked(ctx, cmdOpts),
  );
}

async function submitChangelistUnlocked(ctx: SdContext, cmdOpts: { c?: string; d?: string }): Promise<ResultSet> {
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
    return finalizeMerge(ctx, cmdOpts);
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
      hint: "Check out a branch with 'git switch <branch>' first, or 'sd stream <name>'.",
    });
  }
  const targetRef = onStream ? `refs/sd/streams/${stream}` : head.ref!;
  const targetLabel = onStream ? `stream ${stream}` : targetRef.replace(/^refs\/heads\//, "");

  const pending = readPending(ctx.workspaceDir, ctx.wtName);
  const ch = pending.changelists[cl];
  if (!ch || ch.files.length === 0) {
    const alreadySubmitted = alreadySubmittedFromSelfHeal(ctx, cl);
    if (alreadySubmitted) {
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

    const lockedSubmitBlocked = Array.isArray(lockedCh.blocks)
      ? lockedCh.blocks.some((block) => block?.op === "submit")
      : false;
    if (lockedSubmitBlocked) {
      throw new SodaError({
        sdMessage: `soda: changelist ${cl} is blocked from submitting.`,
        hint: `Run 'sd change --allow-submit ${cl}' to unmark submit blocking for this changelist.`,
      });
    }

    const isNotSubmittable =
      (lockedCh as { protected?: boolean }).protected === true ||
      (lockedCh as { allowSubmit?: boolean }).allowSubmit === false ||
      (lockedCh as { submitAllowed?: boolean }).submitAllowed === false ||
      (lockedCh as { notSubmittable?: boolean }).notSubmittable === true ||
      (lockedCh as { submittable?: boolean }).submittable === false;
    if (isNotSubmittable) {
      throw new SodaError({
        sdMessage: `soda: changelist ${cl} is marked not submittable.`,
        hint: `Run 'sd change --allow-submit ${cl}' to allow submit for this changelist.`,
      });
    }

    // Re-check the carry journal INSIDE the lock. The pre-lock check above is a
    // fast refusal, but a concurrent same-worktree pull could have written the
    // journal in the gap before we took this lock. The journal is written and
    // deleted under this same WORKSPACE lock, so re-checking here cannot race it.
    assertNoCarryJournal(ctx.workspaceDir, ctx.wtName, "submitting");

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
    const headBlobRels = lockedCh.files
      .filter((f) => f.action === "edit" && f.type === "text")
      .map((f) => relRepoPath(f.workspacePath, ctx.repoRoot));
    const headBlobs = head.sha && headBlobRels.length > 0
      ? readBlobsAtBatch(head.sha, headBlobRels, ctx.repoRoot)
      : new Map<string, Buffer | null>();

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
      if (!fs.existsSync(f.workspacePath)) {
        throw new SodaError({
          sdMessage: `soda: opened file missing from workspace: ${f.depotPath}`,
        });
      }
      assertNotSymlink(f.workspacePath, f.depotPath);
      const worktreeBytes: Buffer = fs.readFileSync(f.workspacePath);
      let content: Buffer = worktreeBytes;
      // For a text edit, commit the bytes THIS changelist contributes
      // (HEAD + only this CL's chunks). With no chunk ownership the file
      // is wholly owned, so this is byte-identical to the worktree.
      if (f.action === "edit" && f.type === "text") {
        const headBytes = headBlobs.get(rel) ?? null;
        if (headBytes !== null) {
          const assignments = lockedPending.chunkOwnership?.[f.depotPath] ?? [];
          // Unassigned chunks belong to the file's home: the submitting
          // CL when the file is whole-file here, default when it is split.
          const fallback = assignments.length > 0 ? DEFAULT_CL : cl;
          content = materializeWithOwnership(headBytes, content, assignments, cl, fallback);
        }
      }
      records.push({
        depotPath: f.depotPath,
        rel,
        action: f.action as "edit" | "add",
        mode: currentFileMode(f.workspacePath),
        content,
        wholeFile: content === worktreeBytes || content.equals(worktreeBytes),
      });
    }

    // Hash+write every whole-file blob in ONE `hash-object -w --stdin-paths`
    // spawn instead of one hash-object spawn per file. git re-reads each path
    // and applies the same per-path gitattributes as the --path form, so the
    // stored oid is identical.
    const batchRels = records.filter((r) => r.wholeFile).map((r) => r.rel);
    const batchOids = batchRels.length > 0 ? hashObjectWriteBatch(batchRels, ctx.repoRoot) : [];
    let batchIdx = 0;
    for (const r of records) {
      if (r.action === "delete") {
        continue;
      }
      // Chunk-materialized content differs from the on-disk file, so hash its
      // exact bytes directly rather than re-reading the file.
      r.blob = r.wholeFile ? batchOids[batchIdx++] : hashObjectForPath(r.content as Buffer, ctx.repoRoot, r.rel);
    }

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

    const staged = pal.index.updateIndexInfo(indexInfoLines, { cwd: ctx.repoRoot, env });
    if (staged.status !== 0) {
      throw new Error(`update-index --index-info: ${staged.stderr}`);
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
    const curHeadOnRef = revParse(targetRef, ctx.repoRoot);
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
    refreshUserIndexFromCommit(ctx.repoRoot, newSha, committedEntries.map((e) => e.rel));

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
  // commit and the pending cleanup, to drive a concurrent `sd reopen` and prove
  // the cleanup prunes the submitted file from wherever it now lives. Inert in
  // normal use (no sentinel).
  await awaitBarrier(ctx.workspaceDir, "submit-barrier");
  // Path-specific cleanup. The submitted entries are removed from the source CL.
  // For every OTHER changelist, a submitted path is pruned only if it is now
  // STALE — its worktree content equals HEAD, i.e. the submit fully consumed it
  // (whole file, or a split file all of whose chunks were owned by the source
  // CL). A path that still differs from HEAD is left alone: it is either a split
  // file's sibling chunks or new pending work edited after the commit. This is
  // what keeps a concurrent `sd reopen` from leaving the file ghost-opened while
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
      const source = state.changelists[cl];
      if (cl !== DEFAULT_CL && source && source.files.length === 0) {
        delete state.changelists[cl];
        dropAllAssignmentsForCl(state.chunkOwnership, cl);
      }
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
  const headBytes = readHeadBlob(repoRoot, rel);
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
 * Refresh the user's real .git/index to match a commit for a specific set of
 * paths, without resetting the whole index (which would clobber work the user
 * staged outside soda). Mirrors normal submit's path-by-path index refresh.
 */
function refreshUserIndexFromCommit(repoRoot: string, commit: string, paths: string[]): void {
  if (paths.length === 0) {
    return;
  }
  // One batched ls-tree resolves mode+oid for every path; one batched
  // update-index --index-info writes them. Replaces the per-path ls-tree +
  // update-index pair that made large submits scale by file count.
  const ls = pal.commit.lsTreeInfoZ(commit, paths, { cwd: repoRoot });
  const present = new Map<string, { mode: string; blob: string }>();
  if (ls.status === 0) {
    for (const entry of ls.stdout.split("\0")) {
      if (!entry) {
        continue;
      }
      const tab = entry.indexOf("\t");
      if (tab < 0) {
        continue;
      }
      const m = entry.slice(0, tab).match(/^(\d+) \w+ ([0-9a-f]+)$/);
      if (m) {
        present.set(entry.slice(tab + 1), { mode: m[1], blob: m[2] });
      }
    }
  }
  const lines: string[] = [];
  for (const rel of paths) {
    const hit = present.get(rel);
    if (hit) {
      lines.push(`${hit.mode} ${hit.blob}\t${rel}`);
    } else {
      const r = pal.index.updateIndexForceRemove(rel, { cwd: repoRoot });
      if (r.status !== 0) {
        process.stderr.write(`soda: warning: failed to update user index for ${rel}: ${r.stderr.trim()}\n`);
      }
    }
  }
  const updated = pal.index.updateIndexInfo(lines, { cwd: repoRoot });
  if (updated.status !== 0) {
    process.stderr.write(`soda: warning: failed to update user index (batch): ${updated.stderr.trim()}\n`);
  }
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
export async function finalizeMerge(ctx: SdContext, cmdOpts: { c?: string; d?: string }): Promise<ResultSet> {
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
          `Resolve each with 'sd resolve <file> --accept <ref>' (or edit it and run 'sd resolve <file>'), ` +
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
    const curTip = revParse(t.targetRef, ctx.repoRoot);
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
    ensureRepoLayout(ctx.workspaceDir, ctx.wtName);
    const idxPath = scratchIndexPath(ctx.workspaceDir, ctx.wtName);
    if (fs.existsSync(idxPath)) {
      fs.rmSync(idxPath, { force: true });
    }
    const env = { ...process.env, GIT_INDEX_FILE: idxPath };
    const rt = pal.index.readTree(t.partialTree, { cwd: ctx.repoRoot, env });
    if (rt.status !== 0) {
      throw new Error(`read-tree failed: ${rt.stderr}`);
    }

    const mergedPaths: string[] = [];
    for (const rel of t.conflictPaths) {
      const abs = path.join(ctx.repoRoot, rel);
      mergedPaths.push(rel);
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
    // The full set of paths the merge touched, for pending cleanup and the user
    // index refresh below.
    const union = unionChangedPaths(ctx.repoRoot, t.base, t.currentCommit, t.incomingCommit);

    const wt = pal.index.writeTree({ cwd: ctx.repoRoot, env });
    if (wt.status !== 0) {
      throw new Error(`write-tree: ${wt.stderr}`);
    }
    const tree = wt.stdout.trim();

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

    // The merge is durable; drop the transaction.
    deleteMergeTransaction(ctx.workspaceDir, ctx.wtName);

    // Refresh the user's real .git/index for the merged paths so `git status` is
    // clean after the merge, mirroring normal submit. Only the merged paths are
    // touched, so independently staged work outside the merge survives.
    refreshUserIndexFromCommit(ctx.repoRoot, newSha, union);
    return { newSha, union, txn: t };
  });

  // The merged paths are now in HEAD. Prune a path from pending only if the merge
  // commit fully consumed it (the worktree now equals the committed content). A
  // path the user re-opened with new work before finalize still differs from the
  // merge commit, so it stays opened and is never silently dropped, matching
  // normal submit's consumed-vs-kept rule.
  const unionSet = new Set(result.union);
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const now = new Date().toISOString();
    for (const [clName, c] of Object.entries(state.changelists)) {
      const before = c.files.length;
      const kept: typeof c.files = [];
      for (const f of c.files) {
        const rel = depotToRepoRel(f.depotPath);
        const consumed = unionSet.has(rel) && isPathConsumedByCommit(ctx.repoRoot, result.newSha, rel);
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
