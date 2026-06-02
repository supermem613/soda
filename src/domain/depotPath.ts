import path from "node:path";

/**
 * MVP view spec: //depot/<repo-relative-path> ↔ <repoRoot>/<repo-relative-path>.
 * The user-configurable client view ships in v1; until then this 1:1 mapping
 * is hard coded so depot path strings exist for SD output compatibility.
 */
export const DEPOT_PREFIX = "//depot/";

export function workspaceToDepot(workspacePath: string, repoRoot: string): string {
  const abs = path.resolve(workspacePath);
  const repoAbs = path.resolve(repoRoot);
  if (!abs.toLowerCase().startsWith(repoAbs.toLowerCase())) {
    throw new Error(`Path ${workspacePath} is not under repo root ${repoRoot}`);
  }
  const rel = path.relative(repoAbs, abs).split(path.sep).join("/");
  return DEPOT_PREFIX + rel;
}

export function depotToWorkspace(depotPath: string, repoRoot: string): string {
  if (!depotPath.startsWith(DEPOT_PREFIX)) {
    throw new Error(`Not a depot path: ${depotPath}`);
  }
  const rel = depotPath.substring(DEPOT_PREFIX.length);
  return path.join(repoRoot, rel.split("/").join(path.sep));
}

export function repoRelative(workspacePath: string, repoRoot: string): string {
  const abs = path.resolve(workspacePath);
  const repoAbs = path.resolve(repoRoot);
  return path.relative(repoAbs, abs).split(path.sep).join("/");
}

export function isDepotPath(s: string): boolean {
  return s.startsWith("//");
}
