import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { ResultSet } from "../domain/ResultSet.js";
import { depotToRepoRel, resolveFileArg, runCommand, toDepotPath } from "../runtime.js";
import { ensureChangelist, findOpenedFile, mutatePending, pruneEmptyNamedChangelists } from "../workspace/pending.js";
import { invalidPendingClName, SodaError } from "../errors.js";
import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import { readHeadWorktreeForm } from "../chunks/reconstruct.js";
import { changeSegments, chunkSignature } from "../chunks/ownership.js";
import { assertConcreteRepoFileArg } from "./pathPolicy.js";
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
  return async (spec: string | undefined, cmdOpts: { c?: string; d?: boolean }) => {
    return runCommand("chunk", globals, async (ctx) => {
      const target = cmdOpts.c;
      const unassign = !!cmdOpts.d;
      if (!spec) {
        throw new SodaError({ sdMessage: "Usage: chunk -c <cl> <file>:<start>-<end>  |  chunk -d <file>:<start>-<end>" });
      }
      if (!unassign) {
        if (!target) {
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
      }

      const m = /^(.*):(\d+)-(\d+)$/.exec(spec);
      if (!m) {
        throw new SodaError({ sdMessage: `soda: expected <file>:<startLine>-<endLine>, got "${spec}".` });
      }
      const fileArg = m[1];
      assertConcreteRepoFileArg("chunk", fileArg);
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

      const headBytes = readHeadWorktreeForm(ctx.repoRoot, rel);
      if (headBytes === null) {
        throw new SodaError({
          sdMessage: `soda: ${fileArg} has no HEAD version; chunk assignment needs an existing text file.`,
        });
      }
      const workBytes = fs.readFileSync(abs);

      // Select change segments intersecting the 1-based inclusive range. A pure
      // deletion produces no worktree lines, so it is treated as occupying one
      // worktree line at its position: point at the line that now sits where
      // the deletion happened.
      const lo = startLine - 1;
      const hi = endLine;
      const selected = changeSegments(headBytes, workBytes).filter((s) => {
        const segLo = s.workStart;
        const segHi = s.workStart + Math.max(s.newLines.length, 1);
        return segLo < hi && lo < segHi;
      });
      if (selected.length === 0) {
        throw new SodaError({
          sdMessage: `soda: no changed lines in ${fileArg} within ${startLine}-${endLine}.`,
        });
      }

      if (unassign) {
        return unassignChunks(ctx, depot, selected, workBytes);
      }

      const assignments: ChunkAssignment[] = selected.map((s) => ({
        headStart: s.headStart,
        headLines: s.headLines.length,
        cl: target!,
        sig: chunkSignature(s.headLines, s.newLines),
      }));

      await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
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
        ensureChangelist(state, target!);
        const alreadyInTarget = state.changelists[target!].files.some((f) => f.depotPath === depot);
        if (!alreadyInTarget) {
          const found = findOpenedFile(state, abs);
          state.changelists[target!].files.push({
            workspacePath: abs,
            depotPath: depot,
            action: "edit",
            type: found?.file.type ?? "text",
            haveRev: found?.file.haveRev ?? "head",
            openedAt: new Date().toISOString(),
            auto: false,
          });
          state.changelists[target!].updatedAt = new Date().toISOString();
        }
      });

      const rs = new ResultSet("chunk");
      rs.addRecord(
        [
          { tag: "path", value: depotToRepoRel(depot) },
          { tag: "cl", value: target! },
          { tag: "chunkCount", value: selected.length },
        ],
        `${depotToRepoRel(depot)} - ${selected.length} chunk(s) assigned to change ${target!}.`,
      );
      return rs;
    });
  };
}

/**
 * sd chunk -d: return the selected chunks to the default changelist by removing
 * their assignments, then drop the file from any named changelist that no
 * longer owns any of its chunks.
 */
async function unassignChunks(
  ctx: { workspaceDir: string; wtName: string },
  depot: string,
  selected: Array<{ headStart: number; headLines: Buffer[]; newLines: Buffer[] }>,
  _workBytes: Buffer,
): Promise<ResultSet> {
  let removed = 0;
  await mutatePending(ctx.workspaceDir, ctx.wtName, (state) => {
    const ownership = state.chunkOwnership;
    if (!ownership?.[depot]) {
      return;
    }
    const matches = (a: ChunkAssignment): boolean =>
      selected.some(
        (s) =>
          (a.headStart === s.headStart && a.headLines === s.headLines.length) ||
          (a.sig !== undefined && a.sig === chunkSignature(s.headLines, s.newLines)),
      );
    const affectedCls = new Set(ownership[depot].filter(matches).map((a) => a.cl));
    const remaining = ownership[depot].filter((a) => !matches(a));
    removed = ownership[depot].length - remaining.length;
    if (remaining.length > 0) {
      ownership[depot] = remaining;
    } else {
      delete ownership[depot];
    }
    // Drop the file from named CLs that no longer own any of its chunks.
    for (const cl of affectedCls) {
      const stillOwns = ownership[depot]?.some((a) => a.cl === cl);
      if (!stillOwns && state.changelists[cl]) {
        state.changelists[cl].files = state.changelists[cl].files.filter((f) => f.depotPath !== depot);
        state.changelists[cl].updatedAt = new Date().toISOString();
      }
    }
    pruneEmptyNamedChangelists(state);
  });

  const rs = new ResultSet("chunk");
  rs.addRecord(
    [
      { tag: "path", value: depotToRepoRel(depot) },
      { tag: "action", value: "unassigned" },
      { tag: "chunkCount", value: removed },
    ],
    `${depotToRepoRel(depot)} - ${removed} chunk(s) returned to default.`,
  );
  return rs;
}
