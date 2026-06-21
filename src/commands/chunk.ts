import fs from "node:fs";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { ensureChangelist, findOpenedFile, mutatePending } from "../sidecar/pending.js";
import { invalidPendingClName, SodaError } from "../errors.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import { readHeadBlob } from "../chunks/reconstruct.js";
import { changeSegments, chunkSignature } from "../chunks/ownership.js";
import type { ChunkAssignment, SdGlobalOpts } from "../domain/types.js";

/**
 * sd chunk -c <cl> <file>:<startLine>-<endLine> — assign the changed lines of a
 * text file within the given worktree line range to a changelist.
 *
 * The line range is an input that selects whole change chunks: every change
 * segment whose worktree lines intersect the range is assigned in full (soda
 * already segments at the finest contiguous-run granularity, so a range never
 * splits a chunk). Ownership is anchored to each chunk's HEAD pre-image so it
 * survives re-diffing. Unassigned chunks stay in the default changelist, so one
 * dirty file can be submitted across several changelists.
 */
export function registerChunk(globals: SdGlobalOpts) {
  return async (spec: string | undefined, cmdOpts: { c?: string }) => {
    return runCommand("chunk", globals, async (ctx) => {
      const target = cmdOpts.c;
      if (!target || !spec) {
        throw new SodaError({ sdMessage: "Usage: chunk -c <cl> <file>:<startLine>-<endLine>" });
      }
      if (!isValidPendingClName(target)) {
        throw invalidPendingClName(target);
      }
      if (target === DEFAULT_CL) {
        throw new SodaError({
          sdMessage: "soda: assign chunks to a named changelist; unassigned chunks already belong to default.",
        });
      }

      const m = /^(.*):(\d+)-(\d+)$/.exec(spec);
      if (!m) {
        throw new SodaError({ sdMessage: `soda: expected <file>:<startLine>-<endLine>, got "${spec}".` });
      }
      const fileArg = m[1];
      const startLine = parseInt(m[2], 10);
      const endLine = parseInt(m[3], 10);
      if (startLine < 1 || endLine < startLine) {
        throw new SodaError({ sdMessage: `soda: invalid line range ${startLine}-${endLine}.` });
      }

      const abs = resolveFileArg(fileArg, ctx);
      const depot = toDepotPath(abs, ctx);
      const rel = path.relative(ctx.repoRoot, abs).split(path.sep).join("/");
      if (!fs.existsSync(abs)) {
        throw new SodaError({ sdMessage: `soda: ${fileArg} does not exist.` });
      }

      const headBytes = readHeadBlob(ctx.repoRoot, rel);
      if (headBytes === null) {
        throw new SodaError({
          sdMessage: `soda: ${fileArg} has no HEAD version; chunk assignment needs an existing text file.`,
        });
      }
      const workBytes = fs.readFileSync(abs);

      // Select change segments that PRODUCE worktree lines (edits/insertions)
      // intersecting the requested 1-based inclusive range. Pure deletions
      // produce no worktree lines and are not selectable by a worktree range.
      const lo = startLine - 1;
      const hi = endLine;
      const selected = changeSegments(headBytes, workBytes).filter((s) => {
        if (s.newLines.length === 0) {
          return false;
        }
        const segLo = s.workStart;
        const segHi = s.workStart + s.newLines.length;
        return segLo < hi && lo < segHi;
      });
      if (selected.length === 0) {
        throw new SodaError({
          sdMessage: `soda: no changed lines in ${fileArg} within ${startLine}-${endLine}.`,
        });
      }

      const assignments: ChunkAssignment[] = selected.map((s) => ({
        headStart: s.headStart,
        headLines: s.headLines.length,
        cl: target,
        sig: chunkSignature(s.headLines, s.newLines),
      }));

      await mutatePending(ctx.repoId, ctx.wtName, (state) => {
        const ownership = state.chunkOwnership ?? {};
        const existing = ownership[depot] ?? [];
        // Reassign: drop any prior owner of the same anchors, then record ours.
        const keep = existing.filter(
          (a) => !assignments.some((na) => na.headStart === a.headStart && na.headLines === a.headLines),
        );
        ownership[depot] = [...keep, ...assignments];
        state.chunkOwnership = ownership;

        // The file must be opened in the target CL so `submit -c target` sees
        // it. It also stays opened in default for its unassigned chunks.
        ensureChangelist(state, target);
        const alreadyInTarget = state.changelists[target].files.some((f) => f.depotPath === depot);
        if (!alreadyInTarget) {
          const found = findOpenedFile(state, abs);
          state.changelists[target].files.push({
            workspacePath: abs,
            depotPath: depot,
            action: "edit",
            type: found?.file.type ?? "text",
            haveRev: found?.file.haveRev ?? "head",
            openedAt: new Date().toISOString(),
            auto: false,
          });
          state.changelists[target].updatedAt = new Date().toISOString();
        }
      });

      const rs = new ResultSet("chunk");
      rs.addRecord(
        [
          { tag: "path", value: depotToRepoRel(depot) },
          { tag: "cl", value: target },
          { tag: "chunkCount", value: selected.length },
        ],
        `${depotToRepoRel(depot)} - ${selected.length} chunk(s) assigned to change ${target}.`,
      );
      return rs;
    });
  };
}
