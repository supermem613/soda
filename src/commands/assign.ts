import { ResultSet } from "../domain/ResultSet.js";
import { assertNotSymlink, depotToRepoRel, resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { ensureChangelist, mutatePending, normalizePath, pruneEmptyNamedChangelists } from "../workspace/pending.js";
import { expandPathArgs, type OpenedRef } from "./pathargs.js";
import { fileNotOpened, invalidPendingClName, SodaError } from "../errors.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import type { OpenedFile, SdGlobalOpts } from "../domain/types.js";
import type { SdContext } from "../context.js";
import { invocationWorkingDir } from "./pathPolicy.js";
import { writeOwnershipEvidence } from "../chunks/evidence.js";

/**
 * sd assign -c <cl> <files...> — move opened files between pending CLs.
 *
 * Pure workspace mutation; never touches workspace, git index, or refs.
 * Each file must already be opened. Moving a file to its current CL is a
 * no-op (still exits 0). The target CL is created if it doesn't exist
 * (matches SD behavior — sd creates the CL on assign).
 *
 * Refusal matrix:
 *   - file not opened anywhere → fileNotOpened error.
 *   - missing -c flag → usage error.
 */
export function registerAssign(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { c?: string; d?: string }) => {
    return runCommand("assign", globals, async (ctx) => assignFiles(ctx, files, cmdOpts));
  };
}

export async function assignFiles(ctx: SdContext, files: string[], cmdOpts: { c?: string; d?: string }): Promise<ResultSet> {
  const target = cmdOpts.c;
  if (!target) {
    throw new SodaError({ sdMessage: "Usage: assign -c <changelist#> files..." });
  }
  if (files.length === 0) {
    throw new SodaError({ sdMessage: "Usage: assign -c <changelist#> files..." });
  }
  if (!isValidPendingClName(target)) {
    throw invalidPendingClName(target);
  }

  const rs = new ResultSet("assign");
  let assignedAny = false;

  await mutatePending(ctx.workspaceDir, ctx.wtName, async (state) => {
    ensureChangelist(state, target === DEFAULT_CL ? DEFAULT_CL : target);

    // Expand wildcard args (*.ts, dir/...) against the opened-file set so
    // an agent can group many files into a CL in one call. Literal paths
    // pass through and keep their not-opened error.
    const opened: OpenedRef[] = [];
    for (const ch of Object.values(state.changelists)) {
      for (const f of ch.files) {
        opened.push({ rel: depotToRepoRel(f.depotPath), abs: f.workspacePath });
      }
    }
    const { expanded, unmatched } = expandPathArgs(files, opened, invocationWorkingDir(ctx.globals));
    if (unmatched.length > 0) {
      throw new SodaError({ sdMessage: `soda: no opened files match ${unmatched.join(", ")}` });
    }

    const seen = new Set<string>();
    for (const arg of expanded) {
      const abs = resolveFileArg(arg, ctx);
      // soda does not manage symlinks (round-trip is unsupported; use git
      // directly). Refuse to move one into a changelist with a clear error
      // rather than dereferencing it later.
      assertNotSymlink(abs, depotToRepoRel(toDepotPath(abs, ctx)));
      const key = normalizePath(abs);
      if (seen.has(key)) {
        continue;
      }
      seen.add(key);

      const matches: Array<{ cl: string; file: OpenedFile }> = [];
      for (const [cl, changelist] of Object.entries(state.changelists)) {
        for (const file of changelist.files) {
          if (normalizePath(file.workspacePath) === key) {
            matches.push({ cl, file });
          }
        }
      }
      const opened = matches[0];
      if (!opened) {
        throw fileNotOpened(depotToRepoRel(toDepotPath(abs, ctx)));
      }

      const alreadyInTarget = opened.cl === target;
      const checkpoint = state.ownership?.[opened.file.depotPath];
      if (matches.length === 1 && alreadyInTarget && checkpoint === undefined) {
        rs.addRecord(
          [{ tag: "info", value: `${depotToRepoRel(opened.file.depotPath)} - already in change ${target}` }],
          `${opened.file.depotPath} - already in change ${target}`,
        );
        continue;
      }

      const ownershipArchive = checkpoint === undefined ? undefined
        : await writeOwnershipEvidence(ctx, { [opened.file.depotPath]: checkpoint });
      let keptCanonical = false;
      for (const [cl, changelist] of Object.entries(state.changelists)) {
        const before = changelist.files.length;
        changelist.files = changelist.files.filter((file) => {
          if (normalizePath(file.workspacePath) !== key) {
            return true;
          }
          if (cl === target && file === opened.file && !keptCanonical) {
            keptCanonical = true;
            return true;
          }
          return false;
        });
        if (changelist.files.length !== before) {
          changelist.updatedAt = new Date().toISOString();
        }
      }

      if (!keptCanonical) {
        state.changelists[target].files.push(opened.file);
        state.changelists[target].updatedAt = new Date().toISOString();
      }
      for (const match of matches) {
        if (state.ownership) {
          delete state.ownership[match.file.depotPath];
        }
      }

      // Clear auto flag on promotion. The user is explicitly placing
      // this entry in a CL, so it's now user-promised intent and must
      // survive subsequent auto-discovery cleanups.
      opened.file.auto = false;

      if (alreadyInTarget) {
        rs.addRecord(
          [
            { tag: "info", value: `${depotToRepoRel(opened.file.depotPath)} - already in change ${target}` },
            ...(ownershipArchive === undefined ? [] : [{ tag: "ownershipArchive", value: ownershipArchive }]),
          ],
          `${opened.file.depotPath} - already in change ${target}`,
        );
        continue;
      }

      assignedAny = true;

      rs.addRecord(
        [
          { tag: "path", value: depotToRepoRel(opened.file.depotPath) },
          { tag: "action", value: "assigned" },
          { tag: "cl", value: target },
          { tag: "from", value: opened.cl },
          ...(ownershipArchive === undefined ? [] : [{ tag: "ownershipArchive", value: ownershipArchive }]),
        ],
        `${opened.file.depotPath}#have - assigned; change ${target}`,
      );
    }

    pruneEmptyNamedChangelists(state);

    if (cmdOpts.d !== undefined && assignedAny) {
      state.changelists[target].description = cmdOpts.d;
      state.changelists[target].updatedAt = new Date().toISOString();
    }
  });
  return rs;
}
