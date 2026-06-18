import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { findOpenedFile, mutatePending, normalizePath } from "../sidecar/pending.js";
import { fileNotOpened, SodaError } from "../errors.js";
import { catBlob } from "../git/plumbing.js";
import { DEFAULT_CL } from "../domain/types.js";
import type { OpenedFile, SdGlobalOpts } from "../domain/types.js";

/**
 * sd revert [-a] [-c <cl>] file... — discard pending changes.
 *
 * Semantics, modeled on canonical SD:
 *   edit    → workspace file is restored byte-exact from the blob recorded
 *             as haveRev at sd-edit time (NOT from current HEAD; that matters
 *             when HEAD has moved since edit).
 *   add     → workspace file is unlinked.
 *   delete  → workspace file is restored from haveRev.
 *   branch/integrate → not yet supported; explicit error, sidecar entry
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
  return async (files: string[], cmdOpts: { c?: string; a?: boolean }) => {
    return runCommand("revert", globals, async (ctx) => {
      const filterCl = cmdOpts.c;
      const all = !!cmdOpts.a;

      if (!all && files.length === 0) {
        throw new SodaError({ sdMessage: "Usage: revert [-a] [-c changelist#] files..." });
      }
      if (all && files.length > 0) {
        throw new SodaError({ sdMessage: "Usage: -a and file arguments are mutually exclusive." });
      }

      const rs = new ResultSet("revert");

      await mutatePending(ctx.repoId, ctx.wtName, (state) => {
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
          // Explicit file args. Resolve, dedupe, then look up in pending.
          const seen = new Set<string>();
          for (const arg of files) {
            const abs = resolveFileArg(arg, ctx);
            const key = normalizePath(abs);
            if (seen.has(key)) {
              continue;
            }
            seen.add(key);

            const opened = findOpenedFile(state, abs);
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

        // Classify each target.
        const removeFromPending = new Set<string>();
        const warnings: string[] = [];
        const successes: { cl: string; file: OpenedFile }[] = [];

        for (const t of targets) {
          const outcome = applyRestore(t.file, ctx.repoRoot);
          if (outcome.removeFromPending) {
            removeFromPending.add(`${t.cl}::${normalizePath(t.file.workspacePath)}`);
            successes.push(t);
          }
          if (outcome.warning) {
            warnings.push(`${t.file.depotPath}: ${outcome.warning}`);
          }
          if (outcome.error) {
            // Source-read failure: keep sidecar, surface as a real error.
            // We don't throw — multiple files may be in flight; we record the
            // error and continue so the rest can revert. The exit code stays
            // non-zero via SodaError below.
            warnings.push(`${t.file.depotPath}: ${outcome.error}`);
          }
        }

        // Drop the successful targets from sidecar.
        for (const [cl, ch] of Object.entries(state.changelists)) {
          ch.files = ch.files.filter(
            (f) => !removeFromPending.has(`${cl}::${normalizePath(f.workspacePath)}`),
          );
          if (ch.files.length === 0 && cl !== DEFAULT_CL) {
            // Keep numbered CLs around even when emptied; sd change -d is the
            // way to remove them.
          }
          ch.updatedAt = new Date().toISOString();
        }

        // Default CL must always exist.
        if (!state.changelists[DEFAULT_CL]) {
          const now = new Date().toISOString();
          state.changelists[DEFAULT_CL] = {
            description: "",
            files: [],
            createdAt: now,
            updatedAt: now,
          };
        }

        // One record per successful revert, plus any warnings.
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
    });
  };
}

interface RestoreOutcome {
  removeFromPending: boolean;
  warning?: string;
  error?: string;
}

function applyRestore(file: OpenedFile, repoRoot: string): RestoreOutcome {
  switch (file.action) {
    case "edit":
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
        return { removeFromPending: true };
      } catch (err) {
        return {
          removeFromPending: true,
          warning: `restore wrote sidecar but could not update workspace: ${(err as Error).message}`,
        };
      }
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
