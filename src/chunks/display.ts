import { fs } from "../platform/hostFs.js";
import { checkpointChunkViews, formatOwnedRanges } from "./ownership.js";
import { readOwnershipResolution } from "./store.js";
import type { PendingState } from "../domain/types.js";
import { depotToRepoRel, depotToWorkspace } from "../domain/depotPath.js";

export function ownedChunksLabel(
  ownership: PendingState["ownership"],
  repoRoot: string,
  depotPath: string,
  workspacePath: string,
  action: string,
  type: string,
  cl: string,
): string | null {
  if (action !== "edit" || type !== "text" || ownership?.[depotPath] === undefined || !fs.existsSync(workspacePath)) {
    return null;
  }
  const resolution = readOwnershipResolution(repoRoot, depotPath);
  if (resolution.regions === null) {
    return "unresolved";
  }
  const views = checkpointChunkViews(resolution);
  const ranges = views.flatMap((view) => view.status === "resolved" && view.cl === cl
    ? [{ start: view.worktreeStart, count: view.worktreeLines }] : []);
  const unresolved = views.some((view) => view.status === "unresolved" && view.claims.some((claim) => claim.cl === cl));
  const label = formatOwnedRanges(ranges);
  return unresolved ? [label, "unresolved"].filter(Boolean).join(",") : label || null;
}

export function unresolvedChunkWarnings(ownership: PendingState["ownership"], repoRoot: string): string[] {
  const out: string[] = [];
  for (const depotPath of Object.keys(ownership ?? {})) {
    const abs = depotToWorkspace(depotPath, repoRoot);
    if (!fs.existsSync(abs)) {
      out.push(`soda: ownership for ${depotToRepoRel(depotPath)} is retained, but its working file is missing.`);
      continue;
    }
    const resolution = readOwnershipResolution(repoRoot, depotPath);
    if (resolution.status === "unresolved") {
      const cls = [...new Set(resolution.diagnostics.flatMap((diagnostic) => diagnostic.claims.map((claim) => claim.cl)))];
      out.push(`soda: ownership for ${resolution.path} is unresolved (${cls.join(", ")}). `
        + "Inspect the full-file diff, then explicitly assign a complete region or the whole file.");
    }
  }
  return out;
}
