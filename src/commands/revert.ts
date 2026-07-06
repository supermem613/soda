import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { StructuredResult } from "../domain/StructuredResult.js";
import { depotToRepoRel, resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { guardedMutation } from "../workspace/carryJournal.js";
import { fileHasVisibleChunksForChangelist, findOpenedFile, mutatePending, normalizePath, pruneEmptyNamedChangelists, readPending } from "../workspace/pending.js";
import { expandPathArgs, type OpenedRef } from "./pathargs.js";
import { fileNotOpened, SodaError } from "../errors.js";
import { catBlob, resolveCommit } from "../git/plumbing.js";
import { revertSubmittedChange } from "./revertChange.js";
import { readHeadBlob } from "../chunks/reconstruct.js";
import { dropAssignments, materializeExcludingOwnership } from "../chunks/ownership.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { OpenedFile, PendingState, SdGlobalOpts } from "../domain/types.js";
import type { SdContext } from "../context.js";

/**
 * sd revert [-a] [-c <cl>] file... — discard pending changes.
 *
 * Semantics, modeled on canonical SD:
 *   edit    → workspace file is restored byte-exact from the blob recorded
 *             as haveRev at sd-edit time (NOT from current HEAD; that matters
 *             when HEAD has moved since edit).
 *   add     → workspace file is unlinked.
 *   delete  → workspace file is restored from haveRev.
 *   branch/integrate → not yet supported; explicit error, workspace entry
 *             is left in place so user can recover.
 *
 * Failure classification (recovery matters more than blind progress):
 *   - source-read failure (catBlob throws, haveRev invalid)
 *       → DO NOT remove from pending; fail loudly with per-file error.
 *   - destination failure (file locked, EACCES, mkdir failed)
 *       → REMOVE from pending; emit a warning record. This mirrors SD,
 *         which still un-opens the file even when the workspace write
 *         can't happen (e.g., the user has the file open in another tool).
 *
 * `-a`           revert every opened file (all CLs).
 * `-a -c <cl>`   revert every opened file in <cl>.
 * `file...`      revert listed files only (each must currently be opened).
 * Mixing `-a` with explicit files is an error.
 */
export function registerRevert(globals: SdGlobalOpts) {
  return async (filesOrArgs: string[] | string, cmdOpts: { c?: string; a?: boolean }) => {
    return runCommand("revert", globals, async (ctx) => dispatchRevert(ctx, filesOrArgs, cmdOpts));
  };
}

async function dispatchRevert(
  ctx: SdContext,
  filesOrArgs: string[] | string,
  cmdOpts: { c?: string; a?: boolean },
): Promise<ResultSet | StructuredResult> {
  const files = Array.isArray(filesOrArgs) ? filesOrArgs : [filesOrArgs];
  if (cmdOpts.a || cmdOpts.c) {
    return revertOpenedFiles(ctx, files, cmdOpts);
  }

  if (files.length === 1) {
    const target = files[0];
    const pending = readPending(ctx.workspaceDir, ctx.wtName);
    const resolvedCommit = resolveCommit(target, ctx.repoRoot);
    const opened = findOpenedFile(pending, resolveFileArg(target, ctx));
    const pendingCl = pending.changelists[target];
    if ((resolvedCommit || pendingCl) && opened) {
      throw new SodaError({
        sdMessage: `soda: ambiguous revert target ${target}; it matches both an opened file and a change.`,
        hint: "Disambiguate by passing a file path or a commit/changelist ID.",
      });
    }
    if (resolvedCommit || pendingCl) {
      return guardedMutation(ctx.workspaceDir, ctx.wtName, "reverting", () =>
        revertSubmittedChange(ctx, target, { f: false }, "revert"),
      );
    }
  }

  return revertOpenedFiles(ctx, files, cmdOpts);
}

/**
 * Revert opened files under the carry guard. The guard lives HERE, not at the
 * CLI entrypoint, so every caller (the `sd revert` command and VDiff's revertCl
 * action) is covered: an interrupted pull would otherwise let a revert clear the
 * pending entry and restore base bytes, and the next pull would resurrect the
 * reverted work from the stale journal.
 */
export async function revertOpenedFiles(ctx: SdContext, files: string[], cmdOpts: { c?: string; a?: boolean }): Promise<ResultSet> {
  return guardedMutation(ctx.workspaceDir, ctx.wtName, "reverting", () =>
    revertOpenedFilesInner(ctx, files, cmdOpts),
  );
}

async function revertOpenedFilesInner(ctx: SdContext, files: string[], cmdOpts: { c?: string; a?: boolean }): Promise<ResultSet> {
  const filterCl = cmdOpts.c;
  const all = !!cmdOpts.a;

  if (!all && files.length === 0) {
    throw new SodaError({ sdMessage: "Usage: revert [-a] [-c changelist#] files..." });
  }
  if (all && files.length > 0) {
    throw new SodaError({ sdMessage: "Usage: -a and file arguments are mutually exclusive." });
  }

  const rs = new ResultSet("revert");

  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const targets: { cl: string; file: OpenedFile }[] = [];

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
      // Explicit file args. Expand wildcards against the opened set scoped to -c when present.
      const opened: OpenedRef[] = [];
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

      const seen = new Set<string>();
      for (const arg of expanded) {
        const abs = resolveFileArg(arg, ctx);
        const key = normalizePath(abs);
        if (seen.has(key)) {
          continue;
        }
        seen.add(key);

        const opened = findOpenedInCl(state, abs, filterCl);
        if (!opened) {
          throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
        }
        if (filterCl && opened.cl !== filterCl) {
          throw new SodaError({
            sdMessage: `${toDepotPath(abs, ctx)} - is opened in change ${opened.cl}, not ${filterCl}.`,
          });
        }
        targets.push(opened);
      }
    }

    const removeFromPending = new Set<string>();
    const warnings: string[] = [];
    const successes: { cl: string; file: OpenedFile }[] = [];

    for (const t of targets) {
      const assigns = state.chunkOwnership?.[t.file.depotPath] ?? [];
      const hasChunkAssignments = assigns.length > 0;
      const visibleToCl = hasChunkAssignments && fileHasVisibleChunksForChangelist(state, ctx.repoRoot, t.cl, t.file);
      const outcome =
        t.file.action === "edit" && t.file.type === "text" && hasChunkAssignments
          ? visibleToCl
            ? applyChunkRestore(t.file, t.cl, state, ctx.repoRoot)
            : applyChunkRestore(t.file, t.cl, state, ctx.repoRoot, t.cl)
          : applyRestore(t.file, ctx.repoRoot);
      if (outcome.removeFromPending) {
        removeFromPending.add(`${t.cl}::${normalizePath(t.file.workspacePath)}`);
        successes.push(t);
      }
      if (outcome.warning) {
        warnings.push(`${t.file.depotPath}: ${outcome.warning}`);
      }
      if (outcome.error) {
        warnings.push(`${t.file.depotPath}: ${outcome.error}`);
      }
      if (outcome.staleHead) {
        warnings.push(`${t.file.depotPath}: restored content differs from HEAD; file may be assigned by auto-discovery`);
      }
    }

    for (const [cl, ch] of Object.entries(state.changelists)) {
      ch.files = ch.files.filter(
        (f) => !removeFromPending.has(`${cl}::${normalizePath(f.workspacePath)}`),
      );
      ch.updatedAt = new Date().toISOString();
    }

    for (const t of successes) {
      dropAssignments(state.chunkOwnership, t.file.depotPath, t.cl);
    }

    pruneEmptyNamedChangelists(state);

    if (!state.changelists[DEFAULT_CL]) {
      const now = new Date().toISOString();
      state.changelists[DEFAULT_CL] = {
        description: "",
        files: [],
        createdAt: now,
        updatedAt: now,
      };
    }

    for (const t of successes) {
      rs.addRecord(
        [
          { tag: "path", value: depotToRepoRel(t.file.depotPath) },
          { tag: "action", value: "reverted" },
          { tag: "cl", value: t.cl },
          { tag: "was", value: t.file.action },
        ],
        `${t.file.depotPath}#${t.file.haveRev === "0" ? "none" : "have"} - was ${t.file.action}, reverted`,
      );
    }
    for (const w of warnings) {
      rs.addRecord([{ tag: "warning", value: w }], `warning: ${w}`);
    }
  });
  return rs;
}

interface RestoreOutcome {
  removeFromPending: boolean;
  warning?: string;
  error?: string;
  staleHead?: boolean;
}

/**
 * Find an opened file. When a changelist filter is given, prefer the entry in
 * that changelist (a chunk-split file is opened in several CLs at once), so
 * `revert -c <cl>` targets the right one instead of the first match.
 */
function findOpenedInCl(state: PendingState, abs: string, filterCl: string | undefined): { cl: string; file: OpenedFile } | null {
  if (filterCl) {
    const key = normalizePath(abs);
    const file = state.changelists[filterCl]?.files.find((f) => normalizePath(f.workspacePath) === key);
    if (file) {
      return { cl: filterCl, file };
    }
  }
  return findOpenedFile(state, abs);
}

/**
 * Chunk-aware revert: rewrite the worktree to drop only this changelist's
 * chunks (keeping every sibling changelist's chunks) and remove this CL's chunk
 * assignments for the file. The file's entries in other changelists are left
 * untouched.
 */
function applyChunkRestore(
  file: OpenedFile,
  cl: string,
  state: PendingState,
  repoRoot: string,
  fallbackCl: string = DEFAULT_CL,
): RestoreOutcome {
  const rel = path.relative(repoRoot, file.workspacePath).split(path.sep).join("/");
  const headBytes = readHeadBlob(repoRoot, rel);
  if (headBytes === null) {
    return { removeFromPending: false, error: "cannot read HEAD version for chunk revert" };
  }
  let workBytes: Buffer;
  try {
    workBytes = fs.readFileSync(file.workspacePath);
  } catch (err) {
    return { removeFromPending: false, error: `cannot read workspace file: ${(err as Error).message}` };
  }
  const assignments = state.chunkOwnership?.[file.depotPath] ?? [];
  const reverted = materializeExcludingOwnership(headBytes, workBytes, assignments, cl, fallbackCl);
  try {
    fs.writeFileSync(file.workspacePath, reverted);
  } catch (err) {
    return { removeFromPending: true, warning: `un-opened but could not update workspace: ${(err as Error).message}` };
  }
  const restoredRel = path.relative(repoRoot, file.workspacePath).split(path.sep).join("/");
  const restoredHeadBytes = readHeadBlob(repoRoot, restoredRel);
  if (restoredHeadBytes !== null) {
    try {
      const written = fs.readFileSync(file.workspacePath);
      if (!restoredHeadBytes.equals(written)) {
        return { removeFromPending: true, staleHead: true };
      }
    } catch (err) {
      return {
        removeFromPending: true,
        warning: `could not confirm restored content against HEAD: ${(err as Error).message}`,
      };
    }
  }
  return { removeFromPending: true };
}

function applyRestore(file: OpenedFile, repoRoot: string): RestoreOutcome {
  switch (file.action) {
    case "edit": {
      if (!file.haveRev || file.haveRev === "0") {
        const rel = path.relative(repoRoot, file.workspacePath).split(path.sep).join("/");
        const headBytes = readHeadBlob(repoRoot, rel);
        if (headBytes === null) {
          return {
            removeFromPending: false,
            error: `cannot read HEAD version for ${file.action}`,
          };
        }
        let workBytes: Buffer;
        try {
          workBytes = fs.readFileSync(file.workspacePath);
        } catch (err) {
          return {
            removeFromPending: false,
            error: `cannot read workspace file: ${(err as Error).message}`,
          };
        }
        if (headBytes.equals(workBytes)) {
          return { removeFromPending: true };
        }
        return {
          removeFromPending: false,
          error: `cannot restore (no recorded have-revision for ${file.action})`,
        };
      }
      let content: Buffer;
      try {
        content = catBlob(file.haveRev, repoRoot);
      } catch (err) {
        return {
          removeFromPending: false,
          error: `cannot restore from blob ${file.haveRev}: ${(err as Error).message}`,
        };
      }
      try {
        fs.mkdirSync(path.dirname(file.workspacePath), { recursive: true });
        fs.writeFileSync(file.workspacePath, content);
      } catch (err) {
        return {
          removeFromPending: true,
          warning: `restore wrote workspace but could not update workspace: ${(err as Error).message}`,
        };
      }
      const editRel = path.relative(repoRoot, file.workspacePath).split(path.sep).join("/");
      const editHeadBytes = readHeadBlob(repoRoot, editRel);
      if (editHeadBytes !== null) {
        try {
          const restored = fs.readFileSync(file.workspacePath);
          if (!editHeadBytes.equals(restored)) {
            return { removeFromPending: true, staleHead: true };
          }
        } catch (err) {
          return {
            removeFromPending: true,
            warning: `could not confirm restored content against HEAD: ${(err as Error).message}`,
          };
        }
      }
      return { removeFromPending: true };
    }
    case "delete": {
      if (!file.haveRev || file.haveRev === "0") {
        return {
          removeFromPending: false,
          error: `cannot restore (no recorded have-revision for ${file.action})`,
        };
      }
      let content: Buffer;
      try {
        content = catBlob(file.haveRev, repoRoot);
      } catch (err) {
        return {
          removeFromPending: false,
          error: `cannot restore from blob ${file.haveRev}: ${(err as Error).message}`,
        };
      }
      try {
        fs.mkdirSync(path.dirname(file.workspacePath), { recursive: true });
        fs.writeFileSync(file.workspacePath, content);
      } catch (err) {
        return {
          removeFromPending: true,
          warning: `restore wrote workspace but could not update workspace: ${(err as Error).message}`,
        };
      }
      const deleteRel = path.relative(repoRoot, file.workspacePath).split(path.sep).join("/");
      const deleteHeadBytes = readHeadBlob(repoRoot, deleteRel);
      if (deleteHeadBytes !== null) {
        try {
          const restored = fs.readFileSync(file.workspacePath);
          if (!deleteHeadBytes.equals(restored)) {
            return { removeFromPending: true, staleHead: true };
          }
        } catch (err) {
          return {
            removeFromPending: true,
            warning: `could not confirm restored content against HEAD: ${(err as Error).message}`,
          };
        }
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
          warning: `un-opened but could not remove workspace file: ${(err as Error).message}`,
        };
      }
    }
    case "branch":
    case "integrate":
      return {
        removeFromPending: false,
        error: `revert for action '${file.action}' is not yet implemented`,
      };
    default:
      return {
        removeFromPending: false,
        error: `unknown action '${file.action}'`,
      };
  }
}
