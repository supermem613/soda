#!/usr/bin/env node
import path from "node:path";
import { pathToFileURL } from "node:url";
import { profileConfigPath, profileDir, profileSidequestsRegistryPath, profileSidequestsRoot, workspaceConfigPath } from "../dist/config/paths.js";
import { perfTogglePath } from "../dist/dev/perfToggle.js";
import { findPersistentStoreDescriptorForPath, persistentStoreDescriptor } from "../dist/workspace/persistentStores.js";
import {
  carryGuardDir,
  carryJournalPath,
  conflictsPath,
  counterPath,
  gitInterlockHooksDir,
  mergeTransactionPath,
  metaPath,
  pendingPath,
  resolutionCachePath,
  scratchIndexPath,
  shelvesRoot,
  statePath,
  streamsPath,
  submitAtomicDir,
  worktreesRoot,
} from "../dist/workspace/paths.js";

function parseArgs(args) {
  let repoRoot = process.cwd();
  let checkOnly = false;

  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (arg === "--repo") {
      const next = args[index + 1];
      if (!next) {
        throw new Error("missing value for --repo");
      }
      repoRoot = path.resolve(next);
      index += 1;
    } else if (arg === "--check-only") {
      checkOnly = true;
    }
  }

  return { repoRoot, checkOnly };
}

export async function auditPersistentStores(options = {}) {
  const repoRoot = path.resolve(options.repoRoot ?? process.cwd());
  const startedAt = Date.now();
  const homeDir = path.join(repoRoot, ".audit-home");
  const workspaceDir = path.join(repoRoot, ".sd");
  const wtName = "main";

  const ctx = { repoRoot, workspaceDir, wtName, homeDir };

  const expectationGroups = {
    profile: [
      { type: "path", expectedDescriptorId: "profile-config", candidatePath: profileConfigPath(homeDir), reason: "profile config path" },
      { type: "path", expectedDescriptorId: "profile-sidequests-registry", candidatePath: profileSidequestsRegistryPath(homeDir), reason: "profile registry path" },
      { type: "path", expectedDescriptorId: "profile-sidequest-root", candidatePath: profileSidequestsRoot(homeDir), reason: "profile sidequest root path" },
      { type: "path", expectedDescriptorId: "profile-journal", candidatePath: path.join(profileDir(homeDir), "journal"), reason: "profile journal path" },
      { type: "path", expectedDescriptorId: "profile-perf-reports", candidatePath: path.join(profileDir(homeDir), "perf"), reason: "profile perf reports path" },
      { type: "path", expectedDescriptorId: "profile-vdiff-browser-profile", candidatePath: path.join(profileDir(homeDir), "vdiff", "browser-profile", "Default", "Preferences"), reason: "profile vdiff browser profile path" },
      { type: "path", expectedDescriptorId: "profile-root-lock", candidatePath: path.join(profileDir(homeDir), ".lock"), reason: "profile root lock target" },
      { type: "path", expectedDescriptorId: "profile-root-lock-manager", candidatePath: path.join(profileDir(homeDir), ".lock.lock"), reason: "profile root lock manager target" },
      { type: "path", expectedDescriptorId: "profile-sidequests-registry-temp", candidatePath: path.join(path.dirname(profileSidequestsRegistryPath(homeDir)), `${path.basename(profileSidequestsRegistryPath(homeDir))}.tmp.123.456`), reason: "profile registry atomic temp pattern" },
    ],
    workspace: [
      { type: "path", expectedDescriptorId: "workspace-config", candidatePath: workspaceConfigPath(workspaceDir), reason: "workspace config path" },
      { type: "path", expectedDescriptorId: "workspace-meta", candidatePath: metaPath(workspaceDir), reason: "workspace meta path" },
      { type: "path", expectedDescriptorId: "workspace-repo-identity", candidatePath: path.join(workspaceDir, "repo-id"), reason: "workspace repo identity path" },
      { type: "path", expectedDescriptorId: "workspace-counter", candidatePath: counterPath(workspaceDir), reason: "workspace counter path" },
      { type: "path", expectedDescriptorId: "workspace-streams", candidatePath: streamsPath(workspaceDir), reason: "workspace streams path" },
      { type: "path", expectedDescriptorId: "workspace-resolution-cache", candidatePath: resolutionCachePath(workspaceDir), reason: "workspace resolution cache path" },
      { type: "path", expectedDescriptorId: "workspace-git-hooks", candidatePath: gitInterlockHooksDir(workspaceDir), reason: "workspace git hooks path" },
      { type: "path", expectedDescriptorId: "workspace-git-exclude", candidatePath: path.join(repoRoot, ".git", "info", "exclude"), reason: "workspace git exclude path" },
      { type: "path", expectedDescriptorId: "workspace-root-lock", candidatePath: path.join(workspaceDir, ".lock"), reason: "workspace root lock target" },
      { type: "path", expectedDescriptorId: "workspace-root-lock-manager", candidatePath: path.join(workspaceDir, ".lock.lock"), reason: "workspace root lock manager target" },
      { type: "path", expectedDescriptorId: "workspace-streams-temp", candidatePath: path.join(path.dirname(streamsPath(workspaceDir)), `${path.basename(streamsPath(workspaceDir))}.tmp.123.456`), reason: "workspace streams atomic temp pattern" },
      { type: "path", expectedDescriptorId: "workspace-journal", candidatePath: path.join(workspaceDir, "journal"), reason: "workspace journal path" },
      { type: "path", expectedDescriptorId: "workspace-worktrees-root", candidatePath: worktreesRoot(workspaceDir), reason: "workspace worktrees root path" },
      { type: "path", expectedDescriptorId: "workspace-legacy-sidequests-marker", candidatePath: path.join(workspaceDir, "sidequests.json"), reason: "workspace legacy sidequests marker path" },
      { type: "path", expectedDescriptorId: "workspace-dev-perf-toggle", candidatePath: perfTogglePath(workspaceDir), reason: "workspace dev perf toggle path" },
      { type: "path", expectedDescriptorId: "workspace-perf-reports", candidatePath: path.join(workspaceDir, "perf"), reason: "workspace perf reports path" },
      { type: "path", expectedDescriptorId: "workspace-vdiff-server-state", candidatePath: path.join(workspaceDir, "vdiff", "server-state.json"), reason: "workspace vdiff server state path" },
      { type: "path", expectedDescriptorId: "workspace-vdiff-diagnostics", candidatePath: path.join(repoRoot, ".sd-vdiff-session.json"), reason: "workspace vdiff diagnostics json path" },
      { type: "path", expectedDescriptorId: "workspace-vdiff-diagnostics", candidatePath: path.join(repoRoot, ".sd-vdiff-session.log"), reason: "workspace vdiff diagnostics log path" },
    ],
    worktree: [
      { type: "path", expectedDescriptorId: "worktree-pending", candidatePath: pendingPath(workspaceDir, wtName), reason: "pending path" },
      { type: "path", expectedDescriptorId: "worktree-pending-temp", candidatePath: path.join(path.dirname(pendingPath(workspaceDir, wtName)), `${path.basename(pendingPath(workspaceDir, wtName))}.tmp.123.456`), reason: "pending atomic temp pattern" },
      { type: "path", expectedDescriptorId: "worktree-state-cache", candidatePath: statePath(workspaceDir, wtName), reason: "worktree state cache path" },
      { type: "path", expectedDescriptorId: "worktree-conflicts", candidatePath: conflictsPath(workspaceDir, wtName), reason: "worktree conflicts path" },
      { type: "path", expectedDescriptorId: "worktree-merge-transaction", candidatePath: mergeTransactionPath(workspaceDir, wtName), reason: "worktree merge transaction path" },
      { type: "path", expectedDescriptorId: "worktree-carry-journal", candidatePath: carryJournalPath(workspaceDir, wtName), reason: "worktree carry journal path" },
      { type: "path", expectedDescriptorId: "worktree-carry-guard", candidatePath: carryGuardDir(workspaceDir, wtName), reason: "worktree carry guard path" },
      { type: "path", expectedDescriptorId: "worktree-submit-atomic", candidatePath: submitAtomicDir(workspaceDir, wtName), reason: "worktree submit atomic path" },
      { type: "path", expectedDescriptorId: "worktree-lock", candidatePath: path.join(workspaceDir, "worktrees", wtName, ".lock"), reason: "worktree lock target" },
      { type: "path", expectedDescriptorId: "worktree-lock-manager", candidatePath: path.join(workspaceDir, "worktrees", wtName, ".lock.lock"), reason: "worktree lock manager target" },
      { type: "path", expectedDescriptorId: "worktree-scratch-index", candidatePath: scratchIndexPath(workspaceDir, wtName), reason: "scratch index path" },
      { type: "path", expectedDescriptorId: "worktree-scratch-index-lock", candidatePath: path.join(workspaceDir, "worktrees", wtName, "scratch.idx.lock"), reason: "worktree scratch index lock target" },
      { type: "path", expectedDescriptorId: "worktree-scratch-index-temp", candidatePath: path.join(path.dirname(scratchIndexPath(workspaceDir, wtName)), `${path.basename(scratchIndexPath(workspaceDir, wtName))}.tmp.123.456`), reason: "scratch index atomic temp pattern" },
    ],
    journal: [
      { type: "path", expectedDescriptorId: "journal-undo-history", candidatePath: path.join(workspaceDir, "journal", "undo", "history.json"), reason: "undo history path" },
      { type: "path", expectedDescriptorId: "journal-undo-snapshots", candidatePath: path.join(workspaceDir, "journal", "undo", "snapshots"), reason: "undo snapshots path" },
    ],
    shelves: [
      { type: "path", expectedDescriptorId: "workspace-shelves", candidatePath: shelvesRoot(workspaceDir), reason: "shelves path" },
      { type: "path", expectedDescriptorId: "workspace-shelves-lock", candidatePath: path.join(shelvesRoot(workspaceDir), ".lock"), reason: "shelves lock target" },
      { type: "path", expectedDescriptorId: "workspace-shelves-lock-manager", candidatePath: path.join(shelvesRoot(workspaceDir), ".lock.lock"), reason: "shelves lock manager target" },
      { type: "path", expectedDescriptorId: "workspace-shelf-temp", candidatePath: path.join(shelvesRoot(workspaceDir), "default.dpk.123.tmp"), reason: "shelves atomic temp pattern" },
    ],
    vdiff: [
      { type: "path", expectedDescriptorId: "profile-vdiff-browser-profile", candidatePath: path.join(profileDir(homeDir), "vdiff", "browser-profile", "Default", "Preferences"), reason: "profile vdiff browser profile path" },
      { type: "path", expectedDescriptorId: "workspace-vdiff-server-state", candidatePath: path.join(workspaceDir, "vdiff", "server-state.json"), reason: "workspace vdiff server state path" },
      { type: "path", expectedDescriptorId: "workspace-vdiff-diagnostics", candidatePath: path.join(repoRoot, ".sd-vdiff-session.json"), reason: "workspace vdiff diagnostics json path" },
      { type: "path", expectedDescriptorId: "workspace-vdiff-diagnostics", candidatePath: path.join(repoRoot, ".sd-vdiff-session.log"), reason: "workspace vdiff diagnostics log path" },
    ],
    external: [
      { type: "descriptor", expectedDescriptorId: "external-state-archive", reason: "external state archive descriptor" },
      { type: "descriptor", expectedDescriptorId: "external-journal-archive", reason: "external journal archive descriptor" },
      { type: "descriptor", expectedDescriptorId: "external-pack-archive", reason: "external pack archive descriptor" },
      { type: "descriptor", expectedDescriptorId: "external-vdiff-html", reason: "external vdiff html descriptor" },
    ],
  };

  const expectations = Object.values(expectationGroups).flat();

  const findings = [];
  for (const expectation of expectations) {
    if (expectation.type === "descriptor") {
      try {
        const descriptor = persistentStoreDescriptor(expectation.expectedDescriptorId);
        if (descriptor.id !== expectation.expectedDescriptorId) {
          findings.push({
            expectedDescriptorId: expectation.expectedDescriptorId,
            resolvedDescriptorId: descriptor.id,
            reason: "mismatched",
            source: expectation.reason,
          });
        }
      } catch (error) {
        findings.push({
          expectedDescriptorId: expectation.expectedDescriptorId,
          reason: "missing",
          source: expectation.reason,
          detail: error instanceof Error ? error.message : String(error),
        });
      }
      continue;
    }

    const descriptor = findPersistentStoreDescriptorForPath(expectation.candidatePath, ctx);
    if (!descriptor) {
      findings.push({
        expectedDescriptorId: expectation.expectedDescriptorId,
        candidatePath: expectation.candidatePath,
        reason: "missing",
        source: expectation.reason,
      });
      continue;
    }
    if (descriptor.id !== expectation.expectedDescriptorId) {
      findings.push({
        expectedDescriptorId: expectation.expectedDescriptorId,
        resolvedDescriptorId: descriptor.id,
        candidatePath: expectation.candidatePath,
        reason: "mismatched",
        source: expectation.reason,
      });
    }
  }

  return {
    ok: findings.length === 0,
    findings,
    wallMs: Date.now() - startedAt,
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { repoRoot, checkOnly } = parseArgs(process.argv.slice(2));
  const payload = await auditPersistentStores({ repoRoot });
  process.stdout.write(`${JSON.stringify(payload)}\n`);
  if (checkOnly) {
    process.exit(payload.ok ? 0 : 1);
  }
}
