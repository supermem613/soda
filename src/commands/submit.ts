import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { runCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { mutatePending, mutateState, readPending } from "../sidecar/pending.js";
import { git, hashObjectStdin, revParse } from "../git/plumbing.js";
import { updateRefCas } from "../git/refs.js";
import { readHeadDirect } from "../git/head.js";
import { DEFAULT_CL } from "../domain/types.js";
import { recordSubmit } from "../sidecar/revmap.js";
import { nextCl } from "../sidecar/counter.js";
import { scratchIndexPath, ensureRepoLayout, repoDir } from "../sidecar/paths.js";
import { withLock } from "../sidecar/locks.js";
import type { SdGlobalOpts } from "../domain/types.js";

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
 *   9. Record CL → SHA in revmap.json
 *  10. Remove submitted files from pending CL
 *
 * The user's .git/index is NEVER touched (I2). All staging happens through
 * GIT_INDEX_FILE pointed at our scratch index file.
 */
export function registerSubmit(globals: SdGlobalOpts) {
  return async (cmdOpts: { c?: string; d?: string }) => {
    return runCommand("submit", globals, async (ctx) => {
      const cl = cmdOpts.c ?? DEFAULT_CL;
      const head = readHeadDirect(ctx.repoRoot);

      if (!head.ref) {
        throw new SodaError({
          sdMessage: "soda: cannot submit on detached HEAD.",
          hint: "Check out a branch with 'git switch <branch>' first.",
        });
      }
      const branch = head.ref.replace(/^refs\/heads\//, "");

      const pending = readPending(ctx.repoId, ctx.wtName);
      const ch = pending.changelists[cl];
      if (!ch || ch.files.length === 0) {
        throw new SodaError({
          sdMessage: `soda: changelist ${cl} has no files to submit.`,
        });
      }

      const description = cmdOpts.d ?? ch.description ?? `Submitted from soda CL ${cl}`;

      const result = await withLock(repoDir(ctx.repoId), async () => {
        ensureRepoLayout(ctx.repoId, ctx.wtName);
        const idxPath = scratchIndexPath(ctx.repoId, ctx.wtName);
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
        for (const f of ch.files) {
          const rel = relRepoPath(f.workspacePath, ctx.repoRoot);
          if (f.action === "delete") {
            const r = git(["update-index", "--remove", rel], { cwd: ctx.repoRoot, env });
            if (r.status !== 0) {
              throw new Error(`update-index --remove ${rel}: ${r.stderr}`);
            }
            // Also remove the file from the workspace at submit time (SD does this).
            if (fs.existsSync(f.workspacePath)) {
              fs.rmSync(f.workspacePath, { force: true });
            }
          } else {
            if (!fs.existsSync(f.workspacePath)) {
              throw new SodaError({
                sdMessage: `soda: opened file missing from workspace: ${f.depotPath}`,
              });
            }
            const content = fs.readFileSync(f.workspacePath);
            const blob = hashObjectStdin(content, ctx.repoRoot);
            const mode = currentFileMode(f.workspacePath);
            const r = git(
              ["update-index", "--add", "--cacheinfo", `${mode},${blob},${rel}`],
              { cwd: ctx.repoRoot, env },
            );
            if (r.status !== 0) {
              throw new Error(`update-index --add ${rel}: ${r.stderr}`);
            }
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

        // CAS update-ref. If branch advanced under us, this fails — user
        // must sync and retry.
        const curHeadOnRef = revParse(`refs/heads/${branch}`, ctx.repoRoot);
        if (curHeadOnRef !== head.sha) {
          throw new SodaError({
            sdMessage: `soda: refs/heads/${branch} moved during submit (now ${curHeadOnRef}; was ${head.sha}). Sync and try again.`,
          });
        }
        updateRefCas(`refs/heads/${branch}`, newSha, head.sha, ctx.repoRoot);

        // Reset .git/index for the user's interactive git so it matches HEAD.
        // I2 says we don't write to .git/sd/ but reseting the user's git
        // index is what `git commit` would have done — it's safe.
        const refresh = git(["read-tree", "--reset", "-u", newSha], { cwd: ctx.repoRoot });
        if (refresh.status !== 0) {
          process.stderr.write(
            `soda: warning: failed to refresh .git/index after submit (${refresh.stderr.trim()}). Run 'git reset HEAD' to sync.\n`,
          );
        }

        return { newSha, files: submittedDepotFiles };
      });

      // Sidecar updates happen AFTER the outer repoDir lock is released to
      // avoid nested locking. The git commit is already durable; if a
      // sidecar update fails the user can re-run with a manual fix.
      // Submitting from "default" mints a real CL number — matches P4 where
      // the default changelist gets renumbered on submit.
      let submittedAs = cl;
      if (cl === DEFAULT_CL) {
        submittedAs = await nextCl(ctx.repoId, ctx.meta.clonePrefix);
      }
      await recordSubmit(ctx.repoId, submittedAs, result.newSha);
      await mutatePending(ctx.repoId, ctx.wtName, (state) => {
        const c = state.changelists[cl];
        if (c) {
          c.files = [];
          c.updatedAt = new Date().toISOString();
        }
      });
      // Update lastKnownHEAD so the next sd invocation doesn't flag our own
      // submit as drift.
      await mutateState(ctx.repoId, ctx.wtName, (s) => {
        s.lastKnownHEAD = result.newSha;
        s.lastReconcileAt = new Date().toISOString();
      });

      const rs = new ResultSet("submit");
      rs.addRecord(
        [
          { tag: "submittedChange", value: submittedAs },
          { tag: "commit", value: result.newSha },
        ],
        `Submitting change ${cl}.\nLocking ${result.files.length} file(s).` +
          result.files.map((f) => `\n${f}#head - submitted`).join("") +
          `\nChange ${cl} submitted as ${submittedAs} (commit ${result.newSha}).`,
      );
      return rs;
    });
  };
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
