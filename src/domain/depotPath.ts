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

/**
 * The security boundary, as a standalone primitive independent of any output
 * vocabulary. Resolves a workspace path to its repo-relative POSIX form while
 * enforcing the invariants every command must preserve: the result never
 * escapes the repo root and never names anything under .git/. Unicode is NFC
 * so NFC and NFD spellings dedupe.
 *
 * Keep this decoupled from DEPOT_PREFIX. The agentic surface consumes
 * repo-relative paths directly; the //depot/ string is layered on top only
 * where SD/SDPack serialization still requires it.
 */
export function safeRepoRelative(workspacePath: string, repoRoot: string): string {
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
  return rel.split(path.sep).join("/").normalize("NFC");
}

export function workspaceToDepot(workspacePath: string, repoRoot: string): string {
  return DEPOT_PREFIX + safeRepoRelative(workspacePath, repoRoot);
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

/**
 * Project an internal depot path to its repo-relative POSIX form for output.
 * The //depot/ string still exists internally for workspace storage and SDPack
 * serialization. This one-way projection is what the agentic output surface
 * emits so the depot prefix never reaches a user or an agent.
 */
export function depotToRepoRel(depotPath: string): string {
  return depotPath.startsWith(DEPOT_PREFIX) ? depotPath.slice(DEPOT_PREFIX.length) : depotPath;
}

export function repoRelative(workspacePath: string, repoRoot: string): string {
  const abs = path.resolve(workspacePath);
  const repoAbs = path.resolve(repoRoot);
  return path.relative(repoAbs, abs).split(path.sep).join("/");
}

export function isDepotPath(s: string): boolean {
  return s.startsWith("//");
}
