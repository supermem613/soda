import path from "node:path";
import { isRuntimeNumber } from "../domain/runtime-type.js";

import { mainGitDir } from "../git/head.js";
import { fs, isRealHostFs } from "../platform/hostFs.js";
import { runWindowsAttrib } from "../platform/proc.js";
import { ensureSdExcluded, repoWorkspaceDir } from "./paths.js";

const EXCLUDE_LINE = "/.sd/";

export interface WorkspaceFsParityDeps {
  platform?: NodeJS.Platform;
  /** Returns attrib-style stdout for the target path. Windows only. */
  readAttrib?: (targetPath: string) => { ok: boolean; stdout: string; error?: string };
  /** Sets the Windows Hidden attribute without clearing other attributes. */
  setHidden?: (targetPath: string) => { ok: boolean; error?: string };
}

export interface WorkspaceFsParityReport {
  workspaceDir: string;
  excludePresent: boolean;
  /** True only on Windows when a real directory workspace exists. */
  hiddenRequired: boolean;
  hiddenPresent: boolean;
  workspaceExists: boolean;
  workspaceIsDirectory: boolean;
  workspaceIsSymlink: boolean;
  issues: string[];
  ok: boolean;
}

type DefaultReadAttribResultContract = { ok: boolean; stdout: string; error?: string };
function defaultReadAttrib(targetPath: string): DefaultReadAttribResultContract {
  // Route through the production process seam. Direct process-creation imports
  // fail the no-spawn-bypass guard.
  const result = runWindowsAttrib([targetPath]);
  if (result.error) {
    return { ok: false, stdout: "", error: result.error.message };
  }
  if (isRuntimeNumber(result.status) && result.status !== 0) {
    return { ok: false, stdout: "", error: result.stderr.trim() || `attrib exited ${result.status}` };
  }
  return { ok: true, stdout: result.stdout };
}

type DefaultSetHiddenResultContract = { ok: boolean; error?: string };
function defaultSetHidden(targetPath: string): DefaultSetHiddenResultContract {
  // +H sets Hidden only; attrib preserves other attribute bits.
  const result = runWindowsAttrib(["+H", targetPath]);
  if (result.error) {
    return { ok: false, error: result.error.message };
  }
  if (isRuntimeNumber(result.status) && result.status !== 0) {
    return { ok: false, error: result.stderr.trim() || `attrib +H exited ${result.status}` };
  }
  return { ok: true };
}

/** Parse attrib stdout: attributes sit in the left field before the absolute path. */
export function attribStdoutHasHidden(stdout: string): boolean {
  const line = stdout
    .split(/\r?\n/)
    .map((entry) => entry.trimEnd())
    .find((entry) => entry.length > 0) ?? "";
  if (line.length === 0) {
    return false;
  }
  const pathMatch = line.match(/\s{2,}((?:[A-Za-z]:\\|\\\\).+)$/);
  const attrField = pathMatch ? line.slice(0, line.length - pathMatch[1].length) : line.slice(0, 24);
  return /H/.test(attrField);
}

function excludeFilePath(repoRoot: string): string {
  return path.join(mainGitDir(repoRoot), "info", "exclude");
}

export function isSdExcludePresent(repoRoot: string): boolean {
  let body = "";
  try {
    body = fs.readFileSync(excludeFilePath(repoRoot), "utf8");
  } catch {
    return false;
  }
  return body.split(/\r?\n/).some((line) => line.trim() === EXCLUDE_LINE);
}

type DescribeWorkspaceResultContract = {
  workspaceExists: boolean;
  workspaceIsDirectory: boolean;
  workspaceIsSymlink: boolean;
};
function describeWorkspace(workspaceDir: string): DescribeWorkspaceResultContract {
  try {
    const stat = fs.lstatSync(workspaceDir);
    return {
      workspaceExists: true,
      workspaceIsDirectory: stat.isDirectory() || stat.isSymbolicLink(),
      workspaceIsSymlink: stat.isSymbolicLink(),
    };
  } catch {
    return {
      workspaceExists: false,
      workspaceIsDirectory: false,
      workspaceIsSymlink: false,
    };
  }
}

/**
 * Inspect private-workspace filesystem invariants:
 * - `/.sd/` is in the clone-local `.git/info/exclude`
 * - on Windows, a real (non-symlink) `.sd` directory root carries Hidden
 *
 * Does not mutate. Does not claim ACL or mode-bit parity with `.git`.
 */
export function inspectWorkspaceFsParity(
  repoRoot: string,
  deps: WorkspaceFsParityDeps = {},
): WorkspaceFsParityReport {
  const platform = deps.platform ?? process.platform;
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const excludePresent = isSdExcludePresent(repoRoot);
  const workspaceInfo = describeWorkspace(workspaceDir);
  const issues: string[] = [];

  if (!excludePresent) {
    issues.push("missing /.sd/ in .git/info/exclude");
  }

  // Hidden is a real Windows attribute. In-memory host filesystems used by
  // MemoryPal tests cannot carry it, so only require Hidden on the real host FS.
  const hiddenRequired =
    platform === "win32"
    && isRealHostFs()
    && workspaceInfo.workspaceExists
    && workspaceInfo.workspaceIsDirectory
    && !workspaceInfo.workspaceIsSymlink;

  let hiddenPresent = !hiddenRequired;
  if (hiddenRequired) {
    const readAttrib = deps.readAttrib ?? defaultReadAttrib;
    const read = readAttrib(workspaceDir);
    if (!read.ok) {
      issues.push(`could not read Windows attributes for .sd: ${read.error ?? "unknown error"}`);
      hiddenPresent = false;
    } else {
      hiddenPresent = attribStdoutHasHidden(read.stdout);
      if (!hiddenPresent) {
        issues.push(".sd is missing the Windows Hidden attribute");
      }
    }
  } else if (platform === "win32" && isRealHostFs() && workspaceInfo.workspaceIsSymlink) {
    issues.push(".sd is a symlink/reparse target; Hidden is not applied");
  }

  return {
    workspaceDir,
    excludePresent,
    hiddenRequired,
    hiddenPresent,
    workspaceExists: workspaceInfo.workspaceExists,
    workspaceIsDirectory: workspaceInfo.workspaceIsDirectory,
    workspaceIsSymlink: workspaceInfo.workspaceIsSymlink,
    issues,
    ok: issues.length === 0,
  };
}

/**
 * Ensure private-workspace filesystem invariants. Idempotent and best-effort:
 * never throws for attribute failures, never clears Hidden, never touches
 * permissions. Call from initialize/adopt and `sd doctor fix`.
 */
export function ensureWorkspaceFsParity(
  repoRoot: string,
  deps: WorkspaceFsParityDeps = {},
): WorkspaceFsParityReport {
  ensureSdExcluded(repoRoot);

  const platform = deps.platform ?? process.platform;
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const workspaceInfo = describeWorkspace(workspaceDir);

  if (
    platform === "win32"
    && isRealHostFs()
    && workspaceInfo.workspaceExists
    && workspaceInfo.workspaceIsDirectory
    && !workspaceInfo.workspaceIsSymlink
  ) {
    const readAttrib = deps.readAttrib ?? defaultReadAttrib;
    const setHidden = deps.setHidden ?? defaultSetHidden;
    const read = readAttrib(workspaceDir);
    const alreadyHidden = read.ok && attribStdoutHasHidden(read.stdout);
    if (!alreadyHidden) {
      // Best-effort: doctor surfaces residual drift if this fails.
      setHidden(workspaceDir);
    }
  }

  return inspectWorkspaceFsParity(repoRoot, deps);
}
