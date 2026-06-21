import fs from "node:fs";
import path from "node:path";
import { readHeadBlob } from "./reconstruct.js";
import { formatOwnedRanges, ownedChunkRanges, unresolvedAssignments } from "./ownership.js";
import { DEFAULT_CL, type ChunkOwnership } from "../domain/types.js";
import { depotToRepoRel, depotToWorkspace } from "../domain/depotPath.js";

/**
 * For a chunk-split text file, the compact worktree line ranges changelist `cl`
 * owns (e.g. "2" or "2-4,7"), shared by opened, opened -p, and status. Returns
 * null when the file has no chunk ownership so a whole-file entry renders
 * unchanged. Best-effort: a missing HEAD blob or unreadable worktree file
 * simply omits the annotation.
 */
export function ownedChunksLabel(
  chunkOwnership: ChunkOwnership | undefined,
  repoRoot: string,
  depotPath: string,
  workspacePath: string,
  action: string,
  type: string,
  cl: string,
): string | null {
  if (action !== "edit" || type !== "text") {
    return null;
  }
  const assignments = chunkOwnership?.[depotPath];
  if (!assignments || assignments.length === 0) {
    return null;
  }
  const rel = path.relative(repoRoot, workspacePath).split(path.sep).join("/");
  const headBytes = readHeadBlob(repoRoot, rel);
  if (headBytes === null || !fs.existsSync(workspacePath)) {
    return null;
  }
  const workBytes = fs.readFileSync(workspacePath);
  const ranges = ownedChunkRanges(headBytes, workBytes, assignments, cl, DEFAULT_CL);
  return ranges.length > 0 ? formatOwnedRanges(ranges) : null;
}

/**
 * Warnings for chunk assignments that no longer match any current change (the
 * user edited the chunk's content, so its signature and anchor both drifted).
 * Surfaced by opened so an agent learns the assignment fell back to default
 * rather than silently losing it.
 */
export function unresolvedChunkWarnings(chunkOwnership: ChunkOwnership | undefined, repoRoot: string): string[] {
  const out: string[] = [];
  for (const depotPath of Object.keys(chunkOwnership ?? {})) {
    const assignments = chunkOwnership![depotPath];
    let abs: string;
    try {
      abs = depotToWorkspace(depotPath, repoRoot);
    } catch {
      continue;
    }
    const rel = path.relative(repoRoot, abs).split(path.sep).join("/");
    const headBytes = readHeadBlob(repoRoot, rel);
    if (headBytes === null || !fs.existsSync(abs)) {
      continue;
    }
    const workBytes = fs.readFileSync(abs);
    const unresolved = unresolvedAssignments(headBytes, workBytes, assignments);
    if (unresolved.length > 0) {
      const cls = [...new Set(unresolved.map((a) => a.cl))].join(", ");
      out.push(
        `soda: chunk assignment(s) for ${depotToRepoRel(depotPath)} no longer match any change ` +
          `(${cls}); those chunks fell back to default. Reassign with sd chunk.`,
      );
    }
  }
  return out;
}
