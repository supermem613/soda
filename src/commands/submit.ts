import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { assertNotSymlink, depotToRepoRel, runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { mutatePending, mutateState, readPending } from "../sidecar/pending.js";
import { readConflicts } from "../sidecar/conflicts.js";
import { readStreams, currentStream, mutateStreams } from "../sidecar/streams.js";
import { git, hashObjectStdin, revParse } from "../git/plumbing.js";
import { updateRefCas } from "../git/refs.js";
import { readHeadDirect } from "../git/head.js";
import { readHeadBlob } from "../chunks/reconstruct.js";
import { materializeWithOwnership } from "../chunks/ownership.js";
import { dropAssignments } from "../chunks/ownership.js";
import { DEFAULT_CL, DEFAULT_STREAM } from "../domain/types.js";
import { scratchIndexPath, ensureRepoLayout } from "../sidecar/paths.js";
import { withLock } from "../sidecar/locks.js";
import type { SdGlobalOpts } from "../domain/types.js";
import type { SdContext } from "../context.js";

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
  const cl = cmdOpts.c ?? DEFAULT_CL;
  const head = readHeadDirect(ctx.repoRoot);

  // On a named stream, HEAD is intentionally detached at the stream tip,
  // and submit advances refs/sd/streams/<stream> rather than a branch. A
  // truly detached HEAD (default stream but no branch) is still refused.
  const stream = currentStream(readStreams(ctx.sidecarDir), ctx.wtName);
  const onStream = stream !== DEFAULT_STREAM;

  if (!head.ref && !onStream) {
    throw new SodaError({
      sdMessage: "soda: cannot submit on detached HEAD.",
      hint: "Check out a branch with 'git switch <branch>' first, or 'sd stream <name>'.",
    });
  }
  const targetRef = onStream ? `refs/sd/streams/${stream}` : head.ref!;
  const targetLabel = onStream ? `stream ${stream}` : targetRef.replace(/^refs\/heads\//, "");

  const pending = readPending(ctx.sidecarDir, ctx.wtName);
  const ch = pending.changelists[cl];
  if (!ch || ch.files.length === 0) {
    throw new SodaError({
      sdMessage: `soda: changelist ${cl} has no files to submit.`,
    });
  }

  const description = cmdOpts.d ?? ch.description ?? `Submitted from soda CL ${cl}`;

  const result = await withLock(ctx.sidecarDir, async () => {
    // A carried conflict is unresolved work. Submitting a conflicted file would
    // either commit raw `<<<<<<<` marker text into history or, if the user hand
    // removed the markers without `sd resolve`, finalize the file while leaving
    // an orphaned conflict record behind. The conflict record (not the worktree
    // bytes) is the source of truth for "resolved", so refuse until `sd resolve`
    // clears it. The read MUST be inside this SIDECAR lock and before the worktree
    // byte reads below, so a concurrent pull cannot materialize markers between
    // the gate check and the commit. This is the one gate that keeps marker text
    // out of history.
    const carried = readConflicts(ctx.sidecarDir, ctx.wtName).conflicts;
    if (carried.length > 0) {
      const conflictedPaths = new Set(carried.map((c) => c.path));
      const blocked = ch.files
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

    ensureRepoLayout(ctx.sidecarDir, ctx.wtName);
    const idxPath = scratchIndexPath(ctx.sidecarDir, ctx.wtName);
    if (fs.existsSync(idxPath)) {
      fs.rmSync(idxPath, { force: true });
    }

    const env = { ...process.env, GIT_INDEX_FILE: idxPath };

    // Seed scratch index from HEAD.
    if (head.sha) {
      const r = git(["read-tree", head.sha], { cwd: ctx.repoRoot, env });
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
        for (const f of ch.files) {
          const rel = relRepoPath(f.workspacePath, ctx.repoRoot);
          if (f.action === "delete") {
            // --force-remove drops the entry from the index even when the file
            // is still on disk. Plain --remove only removes entries when the
            // file is already gone, which is not what sd delete wants here.
            const r = git(["update-index", "--force-remove", rel], { cwd: ctx.repoRoot, env });
            if (r.status !== 0) {
              throw new Error(`update-index --force-remove ${rel}: ${r.stderr}`);
            }
            // sd also unlinks the file from the workspace at submit time.
            if (fs.existsSync(f.workspacePath)) {
              fs.rmSync(f.workspacePath, { force: true });
            }
            committedEntries.push({ rel, action: "delete" });
          } else {
            if (!fs.existsSync(f.workspacePath)) {
              throw new SodaError({
                sdMessage: `soda: opened file missing from workspace: ${f.depotPath}`,
              });
            }
            assertNotSymlink(f.workspacePath, f.depotPath);
            let content: Buffer = fs.readFileSync(f.workspacePath);
            // For a text edit, commit the bytes THIS changelist contributes
            // (HEAD + only this CL's chunks). With no chunk ownership the file
            // is wholly owned, so this is byte-identical to the worktree.
            if (f.action === "edit" && f.type === "text") {
              const headBytes = readHeadBlob(ctx.repoRoot, rel);
              if (headBytes !== null) {
                const assignments = pending.chunkOwnership?.[f.depotPath] ?? [];
                // Unassigned chunks belong to the file's home: the submitting
                // CL when the file is whole-file here, default when it is split.
                const fallback = assignments.length > 0 ? DEFAULT_CL : cl;
                content = materializeWithOwnership(headBytes, content, assignments, cl, fallback);
              }
            }
            const blob = hashObjectStdin(content, ctx.repoRoot);
            const mode = currentFileMode(f.workspacePath);
            const r = git(
              ["update-index", "--add", "--cacheinfo", `${mode},${blob},${rel}`],
              { cwd: ctx.repoRoot, env },
            );
            if (r.status !== 0) {
              throw new Error(`update-index --add ${rel}: ${r.stderr}`);
            }
            committedEntries.push({ rel, action: f.action as "edit" | "add", blob, mode });
          }
          submittedDepotFiles.push(f.depotPath);
        }

        const wt = git(["write-tree"], { cwd: ctx.repoRoot, env });
        if (wt.status !== 0) {
          throw new Error(`write-tree: ${wt.stderr}`);
        }
        const tree = wt.stdout.trim();

        const args = ["commit-tree", tree, "-m", description];
        if (head.sha) {
          args.push("-p", head.sha);
        }
        const ct = git(args, { cwd: ctx.repoRoot });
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
          const mv = git(["update-ref", "--no-deref", "HEAD", newSha], { cwd: ctx.repoRoot });
          if (mv.status !== 0) {
            throw new Error(`failed to advance detached HEAD: ${mv.stderr}`);
          }
        }

        // Refresh .git/index for the submitted paths ONLY, so that the user's
        // independently staged changes survive. `git read-tree --reset newSha`
        // (the old approach) overwrites the whole index and would clobber
        // anything the user staged via `git add` outside soda's view.
        //
        // For each committed entry, target only its path in the user's index:
        //   - edit/add → update-index --add --cacheinfo mode,blob,rel
        //   - delete   → update-index --force-remove rel
        for (const e of committedEntries) {
          if (e.action === "delete") {
            const r = git(["update-index", "--force-remove", e.rel], { cwd: ctx.repoRoot });
            if (r.status !== 0) {
              process.stderr.write(
                `soda: warning: failed to update user index for ${e.rel}: ${r.stderr.trim()}\n`,
              );
            }
          } else {
            const r = git(
              ["update-index", "--add", "--cacheinfo", `${e.mode},${e.blob},${e.rel}`],
              { cwd: ctx.repoRoot },
            );
            if (r.status !== 0) {
              process.stderr.write(
                `soda: warning: failed to update user index for ${e.rel}: ${r.stderr.trim()}\n`,
              );
            }
          }
        }

        return { newSha, files: submittedDepotFiles };
  });

  // Sidecar updates happen AFTER the outer repoDir lock is released to
  // avoid nested locking. The git commit is already durable; if a
  // sidecar update fails the user can re-run with a manual fix.
  // The submitted change's identity is its commit sha — no CL number is
  // minted or recorded. Submitting the default CL therefore reports the
  // new commit sha directly, matching git semantics.
  const submittedAs = result.newSha;
  // Path-specific cleanup: remove ONLY the exact depot paths we just
  // submitted. Never `c.files = []` — between the lock release above
  // and this mutate call, another invocation (or the auto-discovery
  // pass on the next command) may have legitimately added new entries
  // to this CL. Wiping wholesale would lose them.
  const submittedSet = new Set(result.files);
  await mutatePending(ctx.sidecarDir, ctx.wtName, (state) => {
    const c = state.changelists[cl];
    if (c) {
      c.files = c.files.filter((f) => !submittedSet.has(f.depotPath));
      c.updatedAt = new Date().toISOString();
    }
    // Prune this CL's chunk assignments for the submitted files. Their
    // chunks are now in HEAD; a lingering assignment could otherwise
    // mis-bind a future identical change.
    for (const depotPath of submittedSet) {
      dropAssignments(state.chunkOwnership, depotPath, cl);
    }
  });
  // Update lastKnownHEAD so the next sd invocation doesn't flag our own
  // submit as drift.
  await mutateState(ctx.sidecarDir, ctx.wtName, (s) => {
    s.lastKnownHEAD = result.newSha;
    s.lastReconcileAt = new Date().toISOString();
  });
  // Mirror the new tip into the stream registry (the ref is the source of
  // truth; this keeps the cached tip in sync).
  if (onStream) {
    await mutateStreams(ctx.sidecarDir, (s) => {
      if (s.streams[stream]) {
        s.streams[stream].tip = result.newSha;
      }
    });
  }

  const rs = new ResultSet("submit");
  rs.addRecord(
    [
      { tag: "submittedChange", value: submittedAs },
      { tag: "commit", value: result.newSha },
    ],
    `Submitting change ${cl}.\nLocking ${result.files.length} file(s).` +
          result.files.map((f) => `\n${f}#head - submitted`).join("") +
          `\nChange ${cl} submitted as ${result.newSha}.`,
  );
  return rs;
}

function relRepoPath(absPath: string, repoRoot: string): string {
  return path.relative(repoRoot, absPath).split("\\").join("/");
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
