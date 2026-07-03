import path from "node:path";

import { fs } from "../platform/hostFs.js";
import { runGitRaw } from "../platform/proc.js";
import { ensureDir, gitInterlockHooksDir, repoWorkspaceDir } from "../workspace/paths.js";

export interface GitInterlockInspection {
  repoRoot: string;
  workspaceDir: string;
  hooksDir: string;
  configuredHooksPath: string | null;
  isManaged: boolean;
  installed: boolean;
}

function normalizeHooksPath(hooksPath: string, repoRoot: string): string {
  const trimmed = hooksPath.trim();
  if (!trimmed) {
    return "";
  }
  if (path.isAbsolute(trimmed)) {
    return path.normalize(trimmed);
  }
  return path.normalize(path.resolve(repoRoot, trimmed));
}

function managedHooksDir(repoRoot: string): string {
  return gitInterlockHooksDir(repoWorkspaceDir(repoRoot));
}

function inspectConfiguredHooksPath(repoRoot: string): string | null {
  const result = runGitRaw(["config", "--get", "core.hooksPath"], { cwd: repoRoot });
  if (result.status === 0) {
    const value = result.stdout.toString("utf8").trim();
    return value.length > 0 ? value : null;
  }
  return null;
}

function isSodaManagedHooksPath(hooksPath: string, repoRoot: string): boolean {
  const normalized = normalizeHooksPath(hooksPath, repoRoot);
  return normalized === managedHooksDir(repoRoot);
}

function writeManagedHook(hooksDir: string, hookName: string, body: string): void {
  const hookPath = path.join(hooksDir, hookName);
  fs.writeFileSync(hookPath, body, "utf8");
  fs.chmodSync(hookPath, 0o755);
}

function hookBody(blockedVerb: string, guidance: string): string {
  return [
    "#!/bin/sh",
    "",
    "if [ \"$(git config --bool --get soda.gitInterlock.allow 2>/dev/null)\" = \"true\" ]; then",
    "  exit 0",
    "fi",
    "",
    `echo 'soda: raw git ${blockedVerb} blocked in this sd-powered repo' >&2`,
    `echo 'Use "${guidance}" instead.' >&2`,
    "exit 1",
    "",
  ].join("\n");
}

function referenceTransactionHook(): string {
  return hookBody("commit", "sd submit");
}

function prePushHook(): string {
  return hookBody("push", "sd push");
}

export function inspectGitInterlock(repoRoot: string): GitInterlockInspection {
  const resolvedRepoRoot = path.resolve(repoRoot);
  const workspaceDir = repoWorkspaceDir(resolvedRepoRoot);
  const hooksDir = managedHooksDir(resolvedRepoRoot);
  const configuredHooksPath = inspectConfiguredHooksPath(resolvedRepoRoot);
  const isManaged = configuredHooksPath ? isSodaManagedHooksPath(configuredHooksPath, resolvedRepoRoot) : false;
  return {
    repoRoot: resolvedRepoRoot,
    workspaceDir,
    hooksDir,
    configuredHooksPath,
    isManaged,
    installed: isManaged,
  };
}

export function installGitInterlock(repoRoot: string): GitInterlockInspection {
  const resolvedRepoRoot = path.resolve(repoRoot);
  const hooksDir = managedHooksDir(resolvedRepoRoot);
  ensureDir(hooksDir);
  writeManagedHook(hooksDir, "reference-transaction", referenceTransactionHook());
  writeManagedHook(hooksDir, "pre-push", prePushHook());

  const configuredHooksPath = inspectConfiguredHooksPath(resolvedRepoRoot);
  const isManaged = configuredHooksPath ? isSodaManagedHooksPath(configuredHooksPath, resolvedRepoRoot) : false;
  if (!configuredHooksPath || isManaged) {
    runGitRaw(["config", "core.hooksPath", hooksDir], { cwd: resolvedRepoRoot });
  }

  return inspectGitInterlock(resolvedRepoRoot);
}
