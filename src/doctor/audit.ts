import { fs } from "../platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { profileDir } from "../config/paths.js";
import { worktreeListPorcelain } from "../git/ops.js";
import { worktreeName } from "../git/head.js";
import { findRepoRoot, repoWorkspaceDir, worktreesRoot } from "../workspace/paths.js";
import { readGlobalSidequests } from "../workspace/globalSidequests.js";
import { listPersistentStoreDescriptors } from "../workspace/persistentStores.js";
import { readPending } from "../workspace/pending.js";
import { readStreams } from "../workspace/streams.js";
import type { PersistentStoreContext } from "../workspace/schemaRegistry.js";
import type { SidequestEntry } from "../domain/types.js";

export interface AuditIssue {
  kind: "unknown-directory" | "missing-path" | "missing-git" | "missing-worktree";
  path: string;
  detail: string;
  safeToFix: boolean;
}

export interface ProfileSdAudit {
  root: string;
  available: boolean;
  issues: AuditIssue[];
}

export interface RepoSdAudit {
  root: string | null;
  available: boolean;
  issues: AuditIssue[];
}

export interface SidequestIntegrityIssue extends AuditIssue {
  entryName: string;
  repoRoot: string;
  state: SidequestEntry["state"];
}

export interface SidequestIntegrityAudit {
  homeDir?: string;
  issues: SidequestIntegrityIssue[];
}

export interface OrphanedWorktreeLedgerEntry {
  name: string;
  path: string;
}

export interface RetainedOrphanedWorktreeLedgerEntry extends OrphanedWorktreeLedgerEntry {
  reason: string;
}

export interface OrphanedWorktreeLedgersAudit {
  reclaimable: OrphanedWorktreeLedgerEntry[];
  retained: RetainedOrphanedWorktreeLedgerEntry[];
}

export interface BrokenSidequestsAuditOptions {
  repoRoot?: string;
}

function sortIssues(issues: AuditIssue[]): AuditIssue[] {
  return [...issues].sort((a, b) => {
    const byPath = a.path.localeCompare(b.path);
    if (byPath !== 0) {
      return byPath;
    }
    return a.kind.localeCompare(b.kind);
  });
}

function collectStructuralCanonicalDirs(root: string, ctx: PersistentStoreContext, scope: "profile" | "workspace"): string[] {
  const targetRoot = path.resolve(root);
  const basenames = new Set<string>();
  for (const descriptor of listPersistentStoreDescriptors()) {
    if (descriptor.scope !== scope) {
      continue;
    }
    for (const candidatePath of descriptor.resolvePaths(ctx)) {
      if (!candidatePath) {
        continue;
      }
      const resolvedPath = path.resolve(candidatePath);
      const relativePath = path.relative(targetRoot, resolvedPath);
      if (!relativePath || relativePath === "." || relativePath.startsWith("..") || path.isAbsolute(relativePath)) {
        continue;
      }
      const [topLevelDir] = relativePath.split(path.sep);
      if (topLevelDir && topLevelDir !== ".") {
        basenames.add(topLevelDir);
      }
    }
  }
  return [...basenames].sort();
}

export function profileStructuralCanonicalDirs(homeDir?: string): readonly string[] {
  const resolvedHomeDir = homeDir ?? os.homedir();
  const ctx: PersistentStoreContext = {
    workspaceDir: "/tmp/workspace",
    repoRoot: "/tmp/repo",
    homeDir: resolvedHomeDir,
  };
  return collectStructuralCanonicalDirs(profileDir(resolvedHomeDir), ctx, "profile");
}

export function repoStructuralCanonicalDirs(workspaceDir: string, repoRoot?: string, homeDir?: string): readonly string[] {
  const resolvedWorkspaceDir = path.resolve(workspaceDir);
  const resolvedRepoRoot = repoRoot ? path.resolve(repoRoot) : resolvedWorkspaceDir;
  const ctx: PersistentStoreContext = {
    workspaceDir: resolvedWorkspaceDir,
    repoRoot: resolvedRepoRoot,
    homeDir: homeDir ?? os.homedir(),
  };
  return collectStructuralCanonicalDirs(resolvedWorkspaceDir, ctx, "workspace");
}

type DescribeStructuralIssueResultContract = { detail: string; safeToFix: boolean };
function describeStructuralIssue(absPath: string, direntName: string, childNames: string[]): DescribeStructuralIssueResultContract {
  const hasContent = childNames.length > 0;
  const isLegacyBlackbox = direntName === "blackbox";
  if (isLegacyBlackbox) {
    return {
      detail: hasContent
        ? `legacy retired journal directory at ${absPath} contains content and can be removed by doctor fix`
        : `legacy retired journal directory at ${absPath} is empty and can be removed`,
      safeToFix: true,
    };
  }
  return {
    detail: hasContent
      ? `unknown noncanonical directory ${direntName} contains content and can be removed by doctor fix`
      : `unknown noncanonical directory ${direntName} is empty and can be removed`,
    safeToFix: true,
  };
}

function collectStructuralIssues(root: string, canonicalDirs: readonly string[]): AuditIssue[] {
  if (!fs.existsSync(root)) {
    return [];
  }
  const stat = fs.statSync(root);
  if (!stat.isDirectory()) {
    return [];
  }
  const dirents = fs.readdirSync(root, { withFileTypes: true });
  const canonicalSet = new Set(canonicalDirs);
  const issues: AuditIssue[] = [];
  for (const dirent of dirents) {
    if (!dirent.isDirectory()) {
      continue;
    }
    if (canonicalSet.has(dirent.name)) {
      continue;
    }
    const absPath = path.resolve(root, dirent.name);
    let childNames: string[] = [];
    try {
      childNames = fs.readdirSync(absPath);
    } catch {
      childNames = [];
    }
    const { detail, safeToFix } = describeStructuralIssue(absPath, dirent.name, childNames);
    issues.push({
      kind: "unknown-directory",
      path: absPath,
      detail,
      safeToFix,
    });
  }
  return sortIssues(issues);
}

function resolveRepoRoot(repoRoot?: string): string | null {
  const start = repoRoot ?? process.cwd();
  try {
    return findRepoRoot(start);
  } catch {
    return null;
  }
}

function isEmptyDir(absPath: string): boolean {
  if (!fs.existsSync(absPath)) {
    return true;
  }
  try {
    const stat = fs.statSync(absPath);
    if (!stat.isDirectory()) {
      return false;
    }
    return fs.readdirSync(absPath).length === 0;
  } catch {
    return false;
  }
}

function buildSidequestIssue(
  entry: SidequestEntry,
  kind: AuditIssue["kind"],
  detail: string,
): SidequestIntegrityIssue {
  return {
    kind,
    path: path.resolve(entry.path),
    detail,
    safeToFix: isEmptyDir(path.resolve(entry.path)),
    entryName: entry.name,
    repoRoot: path.resolve(entry.repoRoot),
    state: entry.state,
  };
}

function normalizeComparablePath(p: string): string {
  const resolved = path.resolve(p);
  return process.platform === "win32" ? resolved.toLowerCase() : resolved;
}

function readGitWorktreePaths(repoRoot: string): Set<string> {
  if (!fs.existsSync(repoRoot)) {
    return new Set<string>();
  }
  if (!fs.existsSync(path.join(repoRoot, ".git"))) {
    return new Set<string>();
  }
  const result = worktreeListPorcelain(repoRoot);
  if (result.status !== 0) {
    return new Set<string>();
  }
  const worktrees = new Set<string>();
  for (const line of result.stdout.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed.startsWith("worktree ")) {
      continue;
    }
    worktrees.add(path.resolve(trimmed.substring("worktree ".length).trim()));
  }
  return worktrees;
}

export function auditOrphanedWorktreeLedgers(repoRoot: string): OrphanedWorktreeLedgersAudit {
  const workspaceDir = repoWorkspaceDir(repoRoot);

  const worktreesDir = worktreesRoot(workspaceDir);
  if (!fs.existsSync(worktreesDir)) {
    return { reclaimable: [], retained: [] };
  }
  const stat = fs.statSync(worktreesDir);
  if (!stat.isDirectory()) {
    return { reclaimable: [], retained: [] };
  }

  const liveNames = new Set<string>();
  for (const name of Object.keys(readStreams(workspaceDir).current)) {
    liveNames.add(name);
  }
  for (const worktreePath of readGitWorktreePaths(repoRoot)) {
    try {
      liveNames.add(worktreeName(worktreePath));
    } catch {
      continue;
    }
  }
  if (fs.existsSync(path.join(repoRoot, ".git"))) {
    try {
      liveNames.add(worktreeName(repoRoot));
    } catch {
      // Ignore unresolved repo root names so one broken registration cannot abort the audit.
    }
  }

  const entries = fs.readdirSync(worktreesDir, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .sort((left, right) => left.localeCompare(right));

  const reclaimable: OrphanedWorktreeLedgerEntry[] = [];
  const retained: RetainedOrphanedWorktreeLedgerEntry[] = [];
  for (const name of entries) {
    if (liveNames.has(name)) {
      continue;
    }
    const ledgerPath = path.resolve(path.join(worktreesDir, name));
    try {
      const pending = readPending(workspaceDir, name);
      const hasPendingFiles = Object.values(pending.changelists).some((changelist) => (changelist.files?.length ?? 0) > 0);
      if (hasPendingFiles) {
        retained.push({ name, path: ledgerPath, reason: "Pending changelist files remain in this ledger." });
      } else {
        reclaimable.push({ name, path: ledgerPath });
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      retained.push({ name, path: ledgerPath, reason: `Unreadable or corrupt pending state: ${message}` });
    }
  }

  const compareEntries = (left: OrphanedWorktreeLedgerEntry, right: OrphanedWorktreeLedgerEntry): number => {
    const byPath = normalizeComparablePath(left.path).localeCompare(normalizeComparablePath(right.path));
    if (byPath !== 0) {
      return byPath;
    }
    return left.name.localeCompare(right.name);
  };

  return {
    reclaimable: reclaimable.sort(compareEntries),
    retained: retained.sort(compareEntries),
  };
}

export function auditProfileSd(homeDir?: string): ProfileSdAudit {
  const root = profileDir(homeDir ?? os.homedir());
  const available = fs.existsSync(root) && fs.statSync(root).isDirectory();
  const canonicalDirs = profileStructuralCanonicalDirs(homeDir);
  return {
    root,
    available,
    issues: collectStructuralIssues(root, canonicalDirs),
  };
}

export async function auditProfileSdAsync(homeDir?: string): Promise<ProfileSdAudit> {
  return auditProfileSd(homeDir);
}

export const auditProfileDotSd = auditProfileSd;

export function auditRepoSd(repoRoot?: string): RepoSdAudit {
  const resolvedRepoRoot = resolveRepoRoot(repoRoot);
  if (!resolvedRepoRoot) {
    return { root: null, available: false, issues: [] };
  }
  let workspaceDir: string;
  try {
    workspaceDir = repoWorkspaceDir(resolvedRepoRoot);
  } catch {
    return { root: null, available: false, issues: [] };
  }
  const canonicalDirs = repoStructuralCanonicalDirs(workspaceDir, resolvedRepoRoot);
  return {
    root: workspaceDir,
    available: true,
    issues: collectStructuralIssues(workspaceDir, canonicalDirs),
  };
}

export async function auditRepoSdAsync(repoRoot?: string): Promise<RepoSdAudit> {
  return auditRepoSd(repoRoot);
}

export const auditRepoDotSd = auditRepoSd;

export function auditBrokenSidequests(homeDir?: string, options: BrokenSidequestsAuditOptions = {}): SidequestIntegrityAudit {
  let registry;
  try {
    registry = readGlobalSidequests(homeDir);
  } catch {
    return { homeDir, issues: [] };
  }
  const issues: SidequestIntegrityIssue[] = [];
  const targetRepoRoot = options.repoRoot ? normalizeComparablePath(options.repoRoot) : null;
  const entries = Object.values(registry.sidequests).filter((entry) => {
    if (entry.state !== "active" && entry.state !== "finishing") {
      return false;
    }
    return targetRepoRoot === null || normalizeComparablePath(entry.repoRoot) === targetRepoRoot;
  });
  for (const entry of entries) {
    const resolvedPath = path.resolve(entry.path);
    if (!fs.existsSync(resolvedPath)) {
      issues.push(
        buildSidequestIssue(entry, "missing-path", `sidequest worktree path is missing: ${entry.path}`),
      );
      continue;
    }
    const dotGit = path.join(resolvedPath, ".git");
    if (!fs.existsSync(dotGit)) {
      issues.push(
        buildSidequestIssue(entry, "missing-git", `sidequest worktree is missing .git: ${entry.path}`),
      );
      continue;
    }
    const repoRoot = path.resolve(entry.repoRoot);
    if (!fs.existsSync(repoRoot) || !fs.existsSync(path.join(repoRoot, ".git"))) {
      continue;
    }
    const worktreePaths = readGitWorktreePaths(repoRoot);
    if (!worktreePaths.has(resolvedPath)) {
      issues.push(
        buildSidequestIssue(entry, "missing-worktree", `sidequest worktree is absent from git worktree list: ${entry.path}`),
      );
    }
  }
  return { homeDir, issues: /* SAFETY: asserted as SidequestIntegrityIssue[]. */ sortIssues(issues) as SidequestIntegrityIssue[] };
}

export async function auditBrokenSidequestsAsync(homeDir?: string): Promise<SidequestIntegrityAudit> {
  return auditBrokenSidequests(homeDir);
}

export const auditBrokenActiveSidequests = auditBrokenSidequests;
export const auditSidequestIntegrity = auditBrokenSidequests;
