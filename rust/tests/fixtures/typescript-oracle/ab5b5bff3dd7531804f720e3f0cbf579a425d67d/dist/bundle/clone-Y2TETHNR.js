import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  initializeOrAdopt
} from "./chunk-FDEHN3H2.js";
import "./chunk-FUS2ZEMR.js";
import {
  invocationWorkingDir,
  resolveRepoWorktreePath
} from "./chunk-ANZCHQB5.js";
import {
  runGlobalCommand
} from "./chunk-IPXSZ7BA.js";
import {
  pal
} from "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import "./chunk-AMUQ37X2.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";
import {
  structured
} from "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/clone.ts
import path from "node:path";
function resolveTarget(globals, targetPath) {
  return resolveRepoWorktreePath(invocationWorkingDir(globals), targetPath);
}
function resolveRemoteUrl(globals, remoteUrl) {
  if (path.isAbsolute(remoteUrl) || /^[a-z][a-z0-9+.-]*:\/\//i.test(remoteUrl) || /^[^\\/]+@[^:]+:.+/.test(remoteUrl)) {
    return remoteUrl;
  }
  return resolveRepoWorktreePath(invocationWorkingDir(globals), remoteUrl);
}
function deriveTargetFromRemote(globals, remoteUrl) {
  const resolvedRemote = resolveRemoteUrl(globals, remoteUrl);
  const normalizedRemote = resolvedRemote.replace(/[\\/]+$/, "");
  const withoutScpHost = normalizedRemote.replace(/^[^@]+@[^:]+:/, "");
  const targetName = withoutScpHost.replace(/^[a-z][a-z0-9+.-]*:\/\/[^/]+/i, "").split(/[\\/]/).filter(Boolean).pop();
  if (!targetName) {
    return void 0;
  }
  const humanishName = targetName.replace(/\.git$/i, "");
  return humanishName.trim() === "" ? void 0 : humanishName;
}
function registerClone(globals) {
  return async (remoteUrl, targetPath) => {
    return runGlobalCommand("clone", globals, async () => {
      if (!remoteUrl || remoteUrl.trim() === "") {
        throw new SodaError({
          sdMessage: "sd clone: a remote URL is required."
        });
      }
      const resolvedRemote = resolveRemoteUrl(globals, remoteUrl);
      let targetDir;
      if (targetPath === void 0) {
        const derivedTarget = deriveTargetFromRemote(globals, remoteUrl);
        if (!derivedTarget) {
          throw new SodaError({
            sdMessage: `sd clone: could not derive a target path from '${resolvedRemote}'. Please provide an explicit path.`
          });
        }
        targetDir = resolveTarget(globals, derivedTarget);
      } else if (!targetPath || targetPath.trim() === "") {
        throw new SodaError({
          sdMessage: "sd clone: a target path is required."
        });
      } else {
        targetDir = resolveTarget(globals, targetPath);
      }
      if (fs.existsSync(targetDir)) {
        throw new SodaError({
          sdMessage: `sd clone: target path '${targetDir}' already exists.`,
          hint: "Choose a path that does not already exist."
        });
      }
      const result = pal.bootstrap.clone(resolvedRemote, targetDir, { cwd: invocationWorkingDir(globals) });
      if (result.status !== 0) {
        throw new SodaError({
          sdMessage: `sd clone: could not clone '${resolvedRemote}' to '${targetDir}': ${result.stderr.trim() || "git clone failed."}`
        });
      }
      await initializeOrAdopt(targetDir, { homeDir: globals.host?.homeDir?.() });
      return structured("clone", { repoRoot: targetDir, remoteUrl: resolvedRemote, remote: "origin", branch: "main" });
    });
  };
}
export {
  registerClone
};
