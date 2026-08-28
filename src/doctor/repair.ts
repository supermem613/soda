import { fs } from "../platform/hostFs.js";
import { mutateGlobalSidequests, readGlobalSidequests } from "../workspace/globalSidequests.js";
import {
  auditBrokenSidequests,
  auditProfileSd,
  auditRepoSd,
  type ProfileSdAudit,
  type RepoSdAudit,
  type SidequestIntegrityAudit,
} from "./audit.js";
import { isRuntimeString } from "../domain/runtime-type.js";

export interface RepairResult {
  removed: string[];
  retained: string[];
  skipped: string[];
  errors: Record<string, string>;
}

type RemoveDirectoryResultContract = { ok: boolean; error?: string };
function removeDirectory(absPath: string): RemoveDirectoryResultContract {
  if (!fs.existsSync(absPath)) {
    return { ok: true };
  }
  try {
    const stat = fs.statSync(absPath);
    if (!stat.isDirectory()) {
      return { ok: false, error: "path is not a directory" };
    }
    fs.rmSync(absPath, { recursive: true, force: true });
    return { ok: true };
  } catch (err) {
    return { ok: false, error: `directory removal failed: ${(/* SAFETY: asserted as Error. */ err as Error).message}` };
  }
}

export async function repairProfileSd(input?: string | ProfileSdAudit): Promise<RepairResult> {
  const homeDir = isRuntimeString(input) ? input : undefined;
  const audit = isRuntimeString(input) || input === undefined ? auditProfileSd(homeDir) : input;
  const removed: string[] = [];
  const retained: string[] = [];
  const skipped: string[] = [];
  const errors: Record<string, string> = {};
  for (const issue of audit.issues) {
    if (issue.kind !== "unknown-directory") {
      continue;
    }
    if (!issue.safeToFix) {
      retained.push(issue.path);
      continue;
    }
    const removal = removeDirectory(issue.path);
    if (removal.ok) {
      removed.push(issue.path);
    } else {
      skipped.push(issue.path);
      errors[issue.path] = removal.error ?? "directory removal failed";
    }
  }
  return { removed, retained, skipped, errors };
}

export async function repairRepoSd(input?: string | RepoSdAudit): Promise<RepairResult> {
  const repoRoot = isRuntimeString(input) ? input : undefined;
  const audit = isRuntimeString(input) || input === undefined ? auditRepoSd(repoRoot) : input;
  const removed: string[] = [];
  const retained: string[] = [];
  const skipped: string[] = [];
  const errors: Record<string, string> = {};
  for (const issue of audit.issues) {
    if (issue.kind !== "unknown-directory") {
      continue;
    }
    if (!issue.safeToFix) {
      retained.push(issue.path);
      continue;
    }
    const removal = removeDirectory(issue.path);
    if (removal.ok) {
      removed.push(issue.path);
    } else {
      skipped.push(issue.path);
      errors[issue.path] = removal.error ?? "directory removal failed";
    }
  }
  return { removed, retained, skipped, errors };
}

export async function repairBrokenSidequests(input?: string | SidequestIntegrityAudit): Promise<RepairResult> {
  const homeDir = isRuntimeString(input) ? input : input?.homeDir;
  const audit = isRuntimeString(input) || input === undefined ? auditBrokenSidequests(homeDir) : input;
  const skipped: string[] = [];
  const safeIssues = audit.issues.filter((issue) => issue.safeToFix);
  if (safeIssues.length === 0) {
    return { removed: [], retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName), skipped: [], errors: {} };
  }
  let registry;
  try {
    registry = readGlobalSidequests(homeDir);
  } catch {
    return {
      removed: [],
      retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName),
      skipped: safeIssues.map((issue) => issue.entryName),
      errors: Object.fromEntries(safeIssues.map((issue) => [issue.entryName, "sidequest registry could not be read"])),
    };
  }
  const namesToDelete = Array.from(new Set(safeIssues.map((issue) => issue.entryName)));
  const existingNames = namesToDelete.filter((name) => registry.sidequests[name] !== undefined);
  if (existingNames.length === 0) {
    return {
      removed: [],
      retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName),
      skipped: namesToDelete,
      errors: Object.fromEntries(namesToDelete.map((name) => [name, "sidequest registry entry was not present"])),
    };
  }
  try {
    await mutateGlobalSidequests(homeDir, (sidequests) => {
      for (const name of existingNames) {
        delete sidequests.sidequests[name];
      }
    });
  } catch {
    return {
      removed: [],
      retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName),
      skipped: [...skipped, ...existingNames],
      errors: Object.fromEntries(existingNames.map((name) => [name, "sidequest registry update failed"])),
    };
  }
  return {
    removed: existingNames,
    retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName),
    skipped: namesToDelete.filter((name) => !existingNames.includes(name)),
    errors: Object.fromEntries(namesToDelete.filter((name) => !existingNames.includes(name)).map((name) => [name, "sidequest registry entry was not present"])),
  };
}

export const repairProfileDotSd = repairProfileSd;
export const repairRepoDotSd = repairRepoSd;
export const repairBrokenActiveSidequests = repairBrokenSidequests;
export const repairSidequestIntegrity = repairBrokenSidequests;
