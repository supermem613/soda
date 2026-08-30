import type { SdGlobalOpts } from "../domain/types.js";
import { structured } from "../domain/StructuredResult.js";
import { SodaError } from "../errors.js";
import { localConfigValue, noteLocalConfigWrite, resetLocalConfigCache, writeLocalConfigValue } from "../git/configCache.js";
import { inspectGitInterlock, installGitInterlock } from "../git/interlock.js";
import { readGitInterlockProvenance } from "../git/interlockMeta.js";
import { runGitRaw } from "../platform/proc.js";
import { runGlobalCommand } from "../runtime.js";
import { repoWorkspaceDir } from "../workspace/paths.js";
import { isRuntimeString } from "../domain/runtime-type.js";

export interface HooksCommandOptions {
  preview?: boolean;
  yes?: boolean;
  rollback?: boolean;
}

function normalizeHooksPath(value: string | null | undefined): string | null {
  if (!isRuntimeString(value)) {
    return null;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function toNormalizedHooksPath(value: string | null | undefined): string | null {
  const normalized = normalizeHooksPath(value);
  return normalized ? normalized.replace(/\\/g, "/") : null;
}

export function registerHooksIntegrate(globals: SdGlobalOpts) {
  return async (opts: HooksCommandOptions = {}) => {
    return runGlobalCommand("hooks", globals, async (ctx) => {
      const repoRoot = ctx.repoRoot;
      if (!repoRoot) {
        throw new SodaError({ sdMessage: "sd hooks: not inside a repository" });
      }

      resetLocalConfigCache();

      if (opts.rollback === true) {
        const workspaceDir = repoWorkspaceDir(repoRoot);
        const provenance = readGitInterlockProvenance({ repoRoot, workspaceDir });
        const priorHooksPath = toNormalizedHooksPath(provenance?.priorHooksPath ?? null);
        if (priorHooksPath) {
          if (!writeLocalConfigValue(repoRoot, "core.hooksPath", priorHooksPath)) {
            const result = runGitRaw(["config", "core.hooksPath", priorHooksPath], { cwd: repoRoot });
            if (result.status !== 0) {
              throw new SodaError({ sdMessage: `sd hooks: could not restore core.hooksPath to '${priorHooksPath}': ${result.stderr.trim() || result.stdout.toString("utf8").trim()}` });
            }
            noteLocalConfigWrite(repoRoot, "core.hooksPath", priorHooksPath);
          }
        }
        resetLocalConfigCache();
        const inspection = inspectGitInterlock(repoRoot);
        return structured("hooks integrate", {
          action: "rollback",
          repoRoot,
          restoredHooksPath: priorHooksPath,
          currentHooksPath: toNormalizedHooksPath(inspection.configuredHooksPath ?? null),
          summary: priorHooksPath ? "rollback-complete" : "rollback-no-op",
          integrated: inspection.healthy && inspection.isManaged,
          protected: inspection.healthy && inspection.isManaged,
        });
      }

      if (opts.yes === true) {
        const inspection = installGitInterlock(repoRoot, { adoptPriorHooks: true });
        resetLocalConfigCache();
        return structured("hooks integrate", {
          action: "install",
          repoRoot,
          currentHooksPath: toNormalizedHooksPath(inspection.configuredHooksPath ?? null),
          managedHooksDir: inspection.hooksDir,
          summary: inspection.healthy && inspection.isManaged ? "integrated" : "needs-attention",
          integrated: inspection.healthy && inspection.isManaged,
          protected: inspection.healthy && inspection.isManaged,
        });
      }

      const inspection = inspectGitInterlock(repoRoot);
      const currentHooksPath = toNormalizedHooksPath(inspection.configuredHooksPath ?? localConfigValue(repoRoot, "core.hooksPath"));
      const contention = inspection.status === "user-owned-hooks-path";
      return structured("hooks integrate", {
        action: "preview",
        repoRoot,
        currentHooksPath,
        managedHooksDir: inspection.hooksDir,
        summary: inspection.isManaged ? "managed-route" : contention ? "hooks-path-contention" : "current-route",
        contention,
        current: {
          configuredHooksPath: currentHooksPath,
          isManaged: inspection.isManaged,
          status: inspection.status,
        },
        managed: {
          hooksDir: inspection.hooksDir,
          installed: inspection.installed,
          healthy: inspection.healthy,
          status: inspection.status,
        },
      });
    });
  };
}

export function registerHooksStatus(globals: SdGlobalOpts) {
  return async () => {
    return runGlobalCommand("hooks", globals, async (ctx) => {
      const repoRoot = ctx.repoRoot;
      if (!repoRoot) {
        throw new SodaError({ sdMessage: "sd hooks: not inside a repository" });
      }

      resetLocalConfigCache();
      const inspection = inspectGitInterlock(repoRoot);
      const integrated = inspection.healthy && inspection.isManaged;
      const contention = inspection.status === "user-owned-hooks-path";
      return structured("hooks status", {
        action: "status",
        repoRoot,
        hooksDir: inspection.hooksDir,
        configuredHooksPath: toNormalizedHooksPath(inspection.configuredHooksPath ?? null),
        isManaged: inspection.isManaged,
        installed: inspection.installed,
        healthy: inspection.healthy,
        status: inspection.status,
        integrated,
        protected: integrated,
        contention,
        summary: integrated ? "integrated/protected" : contention ? "hooks-path-contention" : "needs-attention",
        missingHooks: inspection.missingHooks,
        staleHooks: inspection.staleHooks,
        developerDisabled: inspection.developerDisabled,
      });
    });
  };
}
