import fs from "node:fs";
import { ResultSet } from "../domain/ResultSet.js";
import { assertNotSymlink, depotToRepoRel, fileExists, repoRelative, resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { fileAlreadyOpened, invalidPendingClName, SodaError } from "../errors.js";
import { ensureChangelist, findOpenedFile, mutatePending } from "../sidecar/pending.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { detectFileType } from "./edit.js";
import { lookupBlobAt } from "../git/plumbing.js";
import { readHeadDirect } from "../git/head.js";

/**
 * sd add [-c <cl>] file... — open file(s) for add. File must exist on disk
 * AND must not already be tracked. SD's contract is "add a brand new file";
 * editing a tracked file is `sd edit`, not `sd add`.
 *
 * Refusal matrix:
 *   - path missing        → "missing, can't be added" (warning, not fatal).
 *   - path is a directory → error; sd doesn't recurse and adding a directory
 *                           silently as if it were a file would be a footgun.
 *   - path already tracked → error pointing at `sd edit`.
 *   - path already opened  → fileAlreadyOpened.
 */
export function registerAdd(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { c?: string }) => {
    return runCommand("add", globals, async (ctx) => {
      const cl = cmdOpts.c ?? DEFAULT_CL;
      if (!isValidPendingClName(cl)) {
        throw invalidPendingClName(cl);
      }
      const rs = new ResultSet("add");
      const head = readHeadDirect(ctx.repoRoot);

      await mutatePending(ctx.repoId, ctx.wtName, (state) => {
        ensureChangelist(state, cl);
        for (const f of files) {
          const abs = resolveFileArg(f, ctx);
          const depot = toDepotPath(abs, ctx);

          let stat: fs.Stats | null;
          try {
            stat = fs.statSync(abs);
          } catch {
            stat = null;
          }

          if (!stat) {
            rs.addRecord(
              [{ tag: "warning", value: `${depot} - missing, can't be added` }],
              `${depot} - missing, can't be added`,
            );
            continue;
          }

          assertNotSymlink(abs, depot);

          if (stat.isDirectory()) {
            throw new SodaError({
              sdMessage: `${depot} - is a directory, not a file; sd add does not recurse.`,
            });
          }

          if (!stat.isFile()) {
            throw new SodaError({ sdMessage: `${depot} - is not a regular file.` });
          }

          if (!fileExists(abs)) {
            rs.addRecord(
              [{ tag: "warning", value: `${depot} - missing, can't be added` }],
              `${depot} - missing, can't be added`,
            );
            continue;
          }

          const existing = findOpenedFile(state, abs);
          if (existing) {
            // Auto-promote: an auto-discovered add (untracked file) being
            // explicitly placed in a CL means "I want this opened for add
            // in CL <cl>" — move + clear auto.
            if (existing.file.auto) {
              if (existing.cl !== cl) {
                const src = state.changelists[existing.cl];
                src.files = src.files.filter((f) => f !== existing.file);
                src.updatedAt = new Date().toISOString();
                ensureChangelist(state, cl);
              }
              existing.file.action = "add";
              existing.file.auto = false;
              existing.file.openedAt = new Date().toISOString();
              if (!state.changelists[cl].files.includes(existing.file)) {
                state.changelists[cl].files.push(existing.file);
              }
              state.changelists[cl].updatedAt = new Date().toISOString();
              rs.addRecord(
                [
                  { tag: "path", value: depotToRepoRel(depot) },
                  { tag: "action", value: "add" },
                  { tag: "cl", value: cl },
                ],
                `${depot}#1 - opened for add`,
              );
              continue;
            }
            throw fileAlreadyOpened(depotToRepoRel(depot), existing.file.action, existing.cl);
          }

          // Reject if already tracked in HEAD. Different from "opened":
          // the file exists in the depot's known history.
          if (head.sha) {
            const rel = repoRelative(abs, ctx);
            const existingBlob = lookupBlobAt(head.sha, rel, ctx.repoRoot);
            if (existingBlob) {
              throw new SodaError({
                sdMessage: `${depot} - can't add existing file (already tracked).`,
                hint: "Use 'sd edit' to open a tracked file for change.",
              });
            }
          }

          state.changelists[cl].files.push({
            workspacePath: abs,
            depotPath: depot,
            action: "add",
            type: detectFileType(abs),
            haveRev: "0",
            openedAt: new Date().toISOString(),
          });
          state.changelists[cl].updatedAt = new Date().toISOString();

          rs.addRecord(
            [
              { tag: "path", value: depotToRepoRel(depot) },
              { tag: "action", value: "add" },
              { tag: "cl", value: cl },
            ],
            `${depot}#1 - opened for add`,
          );
        }
      });
      return rs;
    });
  };
}
