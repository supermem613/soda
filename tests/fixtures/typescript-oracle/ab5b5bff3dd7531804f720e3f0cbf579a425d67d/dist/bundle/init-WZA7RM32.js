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

// src/commands/init.ts
function resolveTarget(globals, targetPath) {
  return resolveRepoWorktreePath(invocationWorkingDir(globals), targetPath ?? ".");
}
function registerInit(globals) {
  return async (targetPath) => {
    return runGlobalCommand("init", globals, async () => {
      const targetDir = resolveTarget(globals, targetPath);
      const result = pal.bootstrap.init(targetDir, { cwd: globals.workingDir ?? process.cwd() });
      if (result.status !== 0) {
        throw new SodaError({
          sdMessage: `sd init: could not initialize '${targetDir}': ${result.stderr.trim() || "git init failed."}`
        });
      }
      await initializeOrAdopt(targetDir, { homeDir: globals.host?.homeDir?.() });
      return structured("init", { repoRoot: targetDir, branch: "main" });
    });
  };
}
export {
  registerInit
};
