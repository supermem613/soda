import type { SdGlobalOpts } from "../domain/types.js";
import { structured } from "../domain/StructuredResult.js";
import { SodaError } from "../errors.js";
import { resetLocalConfigCache } from "../git/configCache.js";
import { inspectGitInterlock } from "../git/interlock.js";
import { runGlobalCommand } from "../runtime.js";
import { isRuntimeString } from "../domain/runtime-type.js";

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
