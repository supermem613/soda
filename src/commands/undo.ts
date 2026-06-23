import path from "node:path";
import fs from "node:fs";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, runMutatingCommand, toDepotPath } from "../runtime.js";
import { SodaError } from "../errors.js";
import { ensureChangelist, findOpenedFile, mutatePending, readPending } from "../workspace/pending.js";
import { git, gitBuf, lookupBlobAt, resolveCommit } from "../git/plumbing.js";
import { nextCl } from "../workspace/counter.js";
import { detectFileType } from "../domain/fileType.js";
import type { OpenAction, SdGlobalOpts } from "../domain/types.js";

/**
 * sd undo <cl> [-f] — undo a previously submitted changelist by opening
 * the affected files in a NEW pending CL with inverse actions.
 *
 * Action inversion table:
 *   original Add  -> inverse Delete  (file removed from disk, opened for delete)
 *   original Del  -> inverse Add     (file restored from <sha>^, opened for add)
 *   original Mod  -> inverse Edit    (file restored from <sha>^, opened for edit)
 *
 * `haveRev` is recorded against the user's "have" position which is the
 * post-CL HEAD blob (not the parent). For inverse-add there is no HEAD
 * blob, so haveRev is "0" and the display rev is "1".
 *
 * Guards (always on):
 *   - Arg must resolve to a git commit. Pending CLs route to sd revert.
 *   - Commit must exist as a git object.
 *   - Commit must have exactly one parent (no root, no merge).
 *   - No affected file may be currently opened in any pending CL.
 *   - No affected file may have staged changes in the git index.
 *   - For inverse-add: destination path must be absent (no untracked squatter).
 *
 * Guards bypassable with -f:
 *   - Current HEAD blob must equal the post-CL blob, i.e. no later commits
 *     modified the path. -f overwrites later submitted edits with parent
 *     content; it does NOT preserve them.
 *
 * Apply phase keeps in-memory backups of every working-tree file we touch
 * so a mid-apply failure can roll back the working tree before surfacing.
 *
 * Limitations (documented):
 *   - No git checkout filters (autocrlf, smudge/clean, LFS). We write raw
 *     blob bytes. Repos using filters will see different bytes after undo
 *     vs a normal checkout. Out of scope; tracked as a follow-up.
 *   - Symlinks and submodules: not handled; raw blob bytes will be wrong.
 *   - Renames are folded into add+delete via --no-renames; rename-with-edit
 *     restores via the original path pair.
 *   - User's .git/index is never touched (I2).
 */

interface DiffEntry {
  status: "A" | "M" | "D";
  path: string;
}

interface InverseAction {
  rel: string;
  workspacePath: string;
  depotPath: string;
  inverse: Extract<OpenAction, "edit" | "add" | "delete">;
  // Bytes to write to disk (null for inverse-delete; we unlink instead).
  newContent: Buffer | null;
  // HEAD blob for haveRev. Null for inverse-add (no HEAD entry).
  currentBlob: string | null;
}

export function registerUndo(globals: SdGlobalOpts) {
  return async (cl: string | undefined, cmdOpts: { f?: boolean }) => {
    return runMutatingCommand("undo", globals, "undoing a change", async (ctx) => {
      if (!cl) {
        throw new SodaError({
          sdMessage: "Usage: sd undo <change> [-f]",
          hint: "Pass the changelist number to undo.",
        });
      }

      // Pending CLs are not committed, so they have no commit to undo. Route
      // those to sd revert. Everything else is resolved as a git rev so a
      // full sha, short sha, branch, tag, or HEAD~N all work.
      const pendingForArg = readPending(ctx.workspaceDir, ctx.wtName);
      if (pendingForArg.changelists[cl]) {
        throw new SodaError({
          sdMessage: `soda: change ${cl} is pending, not submitted.`,
          hint: `Use 'sd revert -c ${cl}' to discard pending changes.`,
        });
      }
      const sha = resolveCommit(cl, ctx.repoRoot);
      if (!sha) {
        throw new SodaError({ sdMessage: `Change ${cl} unknown.` });
      }

      const typeCheck = git(["cat-file", "-t", sha], { cwd: ctx.repoRoot });
      if (typeCheck.status !== 0 || typeCheck.stdout.trim() !== "commit") {
        throw new SodaError({
          sdMessage: `soda: change ${cl} points at missing or non-commit object ${sha}.`,
          hint: "Repo history may have been rewritten or pruned.",
        });
      }

      const parents = git(["rev-list", "--parents", "-n", "1", sha], { cwd: ctx.repoRoot });
      if (parents.status !== 0) {
        throw new Error(`rev-list --parents failed: ${parents.stderr}`);
      }
      const parentShas = parents.stdout.trim().split(/\s+/).slice(1);
      if (parentShas.length === 0) {
        throw new SodaError({ sdMessage: `soda: cannot undo initial commit ${cl} (no parent).` });
      }
      if (parentShas.length > 1) {
        throw new SodaError({
          sdMessage: `soda: cannot undo merge commit ${cl} (has ${parentShas.length} parents).`,
        });
      }
      const parent = parentShas[0];

      const diff = git(
        ["diff", "-z", "--name-status", "--no-renames", `${parent}..${sha}`],
        { cwd: ctx.repoRoot },
      );
      if (diff.status !== 0) {
        throw new Error(`git diff failed: ${diff.stderr}`);
      }
      const entries = parseDiffNameStatusZ(diff.stdout);
      if (entries.length === 0) {
        throw new SodaError({ sdMessage: `soda: change ${cl} has no files to undo.` });
      }

      const pending = readPending(ctx.workspaceDir, ctx.wtName);
      const head = git(["rev-parse", "HEAD"], { cwd: ctx.repoRoot });
      const headSha = head.status === 0 ? head.stdout.trim() : null;

      const inverses: InverseAction[] = [];
      for (const e of entries) {
        const rel = e.path;
        const abs = path.resolve(ctx.repoRoot, rel);
        const depot = toDepotPath(abs, ctx);

        const existing = findOpenedFile(pending, abs);
        if (existing) {
          throw new SodaError({
            sdMessage: `${depot} - already opened for ${existing.file.action} in change ${existing.cl}.`,
            hint: `'sd revert ${rel}' first, then retry sd undo.`,
          });
        }

        const targetBlob = lookupBlobAt(sha, rel, ctx.repoRoot);
        const parentBlob = lookupBlobAt(parent, rel, ctx.repoRoot);
        const headBlob = headSha ? lookupBlobAt(headSha, rel, ctx.repoRoot) : null;

        // Staged-index guard: refuse if the path is staged differently from
        // HEAD. -f does NOT bypass this; sd never mutates the user's index.
        const stagedDiff = git(
          ["diff", "--cached", "--quiet", "HEAD", "--", rel],
          { cwd: ctx.repoRoot },
        );
        if (stagedDiff.status === 1) {
          throw new SodaError({
            sdMessage: `${depot} - has staged changes in the git index.`,
            hint: `'git reset HEAD ${rel}' first.`,
          });
        }

        // Modified-since-CL guard. HEAD blob must equal post-CL blob unless -f.
        if (!cmdOpts.f && headBlob !== targetBlob) {
          throw new SodaError({
            sdMessage: `${depot} - has been modified since change ${cl}.`,
            hint: "Use 'sd undo -f' to overwrite later changes with the pre-CL contents.",
          });
        }

        if (e.status === "A") {
          inverses.push({
            rel,
            workspacePath: abs,
            depotPath: depot,
            inverse: "delete",
            newContent: null,
            currentBlob: headBlob,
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
              hint: `Remove '${rel}' first or move it aside.`,
            });
          }
          const cat = gitBuf(["cat-file", "blob", `${parent}:${rel}`], { cwd: ctx.repoRoot });
          if (cat.status !== 0) {
            throw new Error(`cat-file ${parent}:${rel}: ${cat.stderr}`);
          }
          inverses.push({
            rel,
            workspacePath: abs,
            depotPath: depot,
            inverse: "add",
            newContent: cat.stdout,
            currentBlob: null,
          });
          continue;
        }

        // M
        if (!parentBlob) {
          throw new Error(`internal: parent blob missing for M entry ${rel}`);
        }
        const catM = gitBuf(["cat-file", "blob", `${parent}:${rel}`], { cwd: ctx.repoRoot });
        if (catM.status !== 0) {
          throw new Error(`cat-file ${parent}:${rel}: ${catM.stderr}`);
        }
        inverses.push({
          rel,
          workspacePath: abs,
          depotPath: depot,
          inverse: "edit",
          newContent: catM.stdout,
          currentBlob: headBlob,
        });
      }

      const newCl = await nextCl(ctx.workspaceDir, ctx.meta.clonePrefix);

      // Apply with in-memory rollback. Each entry's backup captures whether
      // the path existed and, if so, its bytes — enough to restore on any
      // mid-apply failure before reporting to the user.
      interface Backup {
        abs: string;
        existed: boolean;
        bytes?: Buffer;
      }
      const backups: Backup[] = [];
      try {
        for (const inv of inverses) {
          const existed = fs.existsSync(inv.workspacePath);
          const bytes = existed ? fs.readFileSync(inv.workspacePath) : undefined;
          backups.push({ abs: inv.workspacePath, existed, bytes });
          if (inv.inverse === "delete") {
            if (existed) {
              fs.rmSync(inv.workspacePath, { force: true });
            }
          } else {
            fs.mkdirSync(path.dirname(inv.workspacePath), { recursive: true });
            fs.writeFileSync(inv.workspacePath, inv.newContent ?? Buffer.alloc(0));
          }
        }
      } catch (err) {
        for (const b of backups) {
          try {
            if (b.existed && b.bytes !== undefined) {
              fs.writeFileSync(b.abs, b.bytes);
            } else if (!b.existed && fs.existsSync(b.abs)) {
              fs.rmSync(b.abs, { force: true });
            }
          } catch {
            // Best-effort rollback. Surface the original error regardless.
          }
        }
        throw new SodaError({
          sdMessage: `soda: undo failed mid-apply: ${(err as Error).message}. Working tree rolled back.`,
        });
      }

      const now = new Date().toISOString();
      const description = `Undo of change ${sha}.`;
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
            openedAt: now,
          });
        }
        ch.updatedAt = now;
      });

      const rs = new ResultSet("undo");
      const lines: string[] = [`Change ${newCl} created with ${inverses.length} open file(s).`];
      for (const inv of inverses) {
        const rev = inv.currentBlob ? "head" : "1";
        lines.push(`${inv.depotPath}#${rev} - opened for ${inv.inverse}`);
      }
      rs.addRecord(
        [
          { tag: "cl", value: newCl },
          { tag: "undoOf", value: sha },
          ...inverses.map((inv) => ({ tag: "path" as const, value: depotToRepoRel(inv.depotPath) })),
        ],
        lines.join("\n"),
      );
      return rs;
    });
  };
}

function parseDiffNameStatusZ(out: string): DiffEntry[] {
  // `git diff -z --name-status --no-renames` emits NUL-delimited records:
  //   <status>\0<path>\0<status>\0<path>\0...
  // R (rename) is collapsed to A+D by --no-renames, so we only need A/M/D.
  const entries: DiffEntry[] = [];
  const parts = out.split("\0");
  for (let i = 0; i < parts.length - 1; ) {
    const status = parts[i];
    if (!status) {
      i += 1;
      continue;
    }
    const path = parts[i + 1];
    if (path && (status === "A" || status === "D" || status === "M")) {
      entries.push({ status, path });
    }
    i += 2;
  }
  return entries;
}
