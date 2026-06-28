import fs from "node:fs";
import { mutateGlobalSidequests, readGlobalSidequests } from "../workspace/globalSidequests.js";
import {
  auditBrokenSidequests,
  auditProfileSd,
  auditRepoSd,
  type ProfileSdAudit,
  type RepoSdAudit,
  type SidequestIntegrityAudit,
} from "./audit.js";

export interface RepairResult {
  removed: string[];
  retained: string[];
  skipped: string[];
}

function removeEmptyDirectory(absPath: string): boolean {
  if (!fs.existsSync(absPath)) {
    return true;
  }
  try {
    const stat = fs.statSync(absPath);
    if (!stat.isDirectory()) {
      return false;
    }
    const entries = fs.readdirSync(absPath);
    if (entries.length > 0) {
      return false;
    }
    fs.rmdirSync(absPath);
    return true;
  } catch {
    return false;
  }
}

export async function repairProfileSd(input?: string | ProfileSdAudit): Promise<RepairResult> {
  const homeDir = typeof input === "string" ? input : undefined;
  const audit = typeof input === "string" || input === undefined ? auditProfileSd(homeDir) : input;
  const removed: string[] = [];
  const retained: string[] = [];
  const skipped: string[] = [];
  for (const issue of audit.issues) {
    if (issue.kind !== "unknown-directory") {
      continue;
    }
    if (!issue.safeToFix) {
      retained.push(issue.path);
      continue;
    }
    if (removeEmptyDirectory(issue.path)) {
      removed.push(issue.path);
    } else {
      skipped.push(issue.path);
    }
  }
  return { removed, retained, skipped };
}

export async function repairRepoSd(input?: string | RepoSdAudit): Promise<RepairResult> {
  const repoRoot = typeof input === "string" ? input : undefined;
  const audit = typeof input === "string" || input === undefined ? auditRepoSd(repoRoot) : input;
  const removed: string[] = [];
  const retained: string[] = [];
  const skipped: string[] = [];
  for (const issue of audit.issues) {
    if (issue.kind !== "unknown-directory") {
      continue;
    }
    if (!issue.safeToFix) {
      retained.push(issue.path);
      continue;
    }
    if (removeEmptyDirectory(issue.path)) {
      removed.push(issue.path);
    } else {
      skipped.push(issue.path);
    }
  }
  return { removed, retained, skipped };
}

export async function repairBrokenSidequests(input?: string | SidequestIntegrityAudit): Promise<RepairResult> {
  const homeDir = typeof input === "string" ? input : undefined;
  const audit = typeof input === "string" || input === undefined ? auditBrokenSidequests(homeDir) : input;
  const skipped: string[] = [];
  const safeIssues = audit.issues.filter((issue) => issue.safeToFix);
  if (safeIssues.length === 0) {
    return { removed: [], retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName), skipped: [] };
  }
  let registry;
  try {
    registry = readGlobalSidequests(homeDir);
  } catch {
    return {
      removed: [],
      retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName),
      skipped: safeIssues.map((issue) => issue.entryName),
    };
  }
  const namesToDelete = Array.from(new Set(safeIssues.map((issue) => issue.entryName)));
  const existingNames = namesToDelete.filter((name) => registry.sidequests[name] !== undefined);
  if (existingNames.length === 0) {
    return {
      removed: [],
      retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName),
      skipped: namesToDelete,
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
    };
  }
  return {
    removed: existingNames,
    retained: audit.issues.filter((issue) => !issue.safeToFix).map((issue) => issue.entryName),
    skipped: namesToDelete.filter((name) => !existingNames.includes(name)),
  };
}

export const repairProfileDotSd = repairProfileSd;
export const repairRepoDotSd = repairRepoSd;
export const repairBrokenActiveSidequests = repairBrokenSidequests;
export const repairSidequestIntegrity = repairBrokenSidequests;
