import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  runGlobalCommand
} from "./chunk-IPXSZ7BA.js";
import "./chunk-EV4QPXXP.js";
import {
  inspectGitInterlock
} from "./chunk-25AFDZPO.js";
import {
  resetLocalConfigCache
} from "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import {
  structured
} from "./chunk-RV4J47W2.js";
import {
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/hooks.ts
function normalizeHooksPath(value) {
  if (!isRuntimeString(value)) {
    return null;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}
function toNormalizedHooksPath(value) {
  const normalized = normalizeHooksPath(value);
  return normalized ? normalized.replace(/\\/g, "/") : null;
}
function registerHooksStatus(globals) {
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
        developerDisabled: inspection.developerDisabled
      });
    });
  };
}
export {
  registerHooksStatus
};
