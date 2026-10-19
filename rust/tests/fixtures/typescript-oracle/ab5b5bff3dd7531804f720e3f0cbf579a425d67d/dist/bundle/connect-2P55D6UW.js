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
import "./chunk-3HOS3ZNI.js";
import {
  structured
} from "./chunk-RV4J47W2.js";
import "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/connect.ts
import path from "node:path";
function resolveTarget(globals, targetPath) {
  return resolveRepoWorktreePath(invocationWorkingDir(globals), targetPath ?? ".");
}
function resolveRemoteUrl(globals, remoteUrl) {
  if (path.isAbsolute(remoteUrl) || /^[a-z][a-z0-9+.-]*:\/\//i.test(remoteUrl) || /^[^\\/]+@[^:]+:.+/.test(remoteUrl)) {
    return remoteUrl;
  }
  return resolveRepoWorktreePath(invocationWorkingDir(globals), remoteUrl);
}
function registerConnect(globals) {
  return async (remoteUrl, targetPath) => {
    return runGlobalCommand("connect", globals, async () => {
      if (!remoteUrl || remoteUrl.trim() === "") {
        throw new SodaError({
          sdMessage: "sd connect: a remote URL is required."
        });
      }
      const resolvedRemote = resolveRemoteUrl(globals, remoteUrl);
      const targetDir = resolveTarget(globals, targetPath);
      const result = pal.bootstrap.connect(resolvedRemote, targetDir, { cwd: targetDir });
      if (result.status !== 0) {
        throw new SodaError({
          sdMessage: `sd connect: could not connect '${targetDir}' to '${resolvedRemote}': ${result.stderr.trim() || "git remote connect failed."}`
        });
      }
      await initializeOrAdopt(targetDir, { homeDir: globals.host?.homeDir?.() });
      return structured("connect", { repoRoot: targetDir, remoteUrl: resolvedRemote, remote: "origin", branch: "main" });
    });
  };
}
export {
  registerConnect
};
