import path from "node:path";
import { SodaError } from "../errors.js";

/**
 * View spec: //depot/<repo-relative-path> ↔ <repoRoot>/<repo-relative-path>.
 * User-configurable client views are a planned follow-up; until then this
 * 1:1 mapping is hard coded so depot path strings exist for SD output
 * compatibility.
 *
 * Boundary rules enforced here so EVERY command path-resolves through one
 * choke point:
 *   - workspace path must resolve under the repo root (no sibling slip).
 *   - `.git/**` is forbidden as a depot path. sd commands must never touch
 *     git internals via the depot view.
 *   - unicode filenames are compared in NFC so NFC and NFD spellings dedupe.
 *
 * Boundary violations throw SodaError so the CLI emits a clean SD-style
 * message rather than "internal error".
 */
export const DEPOT_PREFIX = "//depot/";

const GIT_DIR_RE = /(^|[\\/])\.git([\\/]|$)/;

export function workspaceToDepot(workspacePath: string, repoRoot: string): string {
  const abs = path.resolve(workspacePath);
  const repoAbs = path.resolve(repoRoot);
  const rel = path.relative(repoAbs, abs);
  if (rel === "" || rel === ".") {
    throw new SodaError({ sdMessage: `${workspacePath} - is the repo root, not a file.` });
  }
  if (rel.startsWith("..") || path.isAbsolute(rel)) {
    throw new SodaError({ sdMessage: `${workspacePath} - path is not under repo root ${repoRoot}.` });
  }
  if (GIT_DIR_RE.test(rel)) {
    throw new SodaError({ sdMessage: `${workspacePath} - path is under .git/ and is not allowed.` });
  }
  const posix = rel.split(path.sep).join("/").normalize("NFC");
  return DEPOT_PREFIX + posix;
}

export function depotToWorkspace(depotPath: string, repoRoot: string): string {
  if (!depotPath.startsWith(DEPOT_PREFIX)) {
    throw new SodaError({ sdMessage: `${depotPath} - not a depot path.` });
  }
  const rel = depotPath.substring(DEPOT_PREFIX.length);
  if (GIT_DIR_RE.test(rel)) {
    throw new SodaError({ sdMessage: `${depotPath} - depot path maps under .git/ and is not allowed.` });
  }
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
