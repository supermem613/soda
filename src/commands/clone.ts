import { fs } from "../platform/hostFs.js";
import path from "node:path";
import type { SdGlobalOpts } from "../domain/types.js";
import { structured } from "../domain/StructuredResult.js";
import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";
import { runGlobalCommand } from "../runtime.js";
import { initializeOrAdopt } from "../workspace/initialize.js";

function resolveTarget(globals: SdGlobalOpts, targetPath: string): string {
  return path.resolve(globals.workingDir ?? process.cwd(), targetPath);
}

function resolveRemoteUrl(globals: SdGlobalOpts, remoteUrl: string): string {
  if (path.isAbsolute(remoteUrl)) {
    return remoteUrl;
  }
  return path.resolve(globals.workingDir ?? process.cwd(), remoteUrl);
}

export function registerClone(globals: SdGlobalOpts) {
  return async (remoteUrl: string, targetPath: string) => {
    return runGlobalCommand("clone", globals, async () => {
      if (!remoteUrl || remoteUrl.trim() === "") {
        throw new SodaError({
          sdMessage: "sd clone: a remote URL is required.",
        });
      }
      if (!targetPath || targetPath.trim() === "") {
        throw new SodaError({
          sdMessage: "sd clone: a target path is required.",
        });
      }
      const resolvedRemote = resolveRemoteUrl(globals, remoteUrl);
      const targetDir = resolveTarget(globals, targetPath);
      if (fs.existsSync(targetDir)) {
        throw new SodaError({
          sdMessage: `sd clone: target path '${targetDir}' already exists.`,
          hint: "Choose a path that does not already exist.",
        });
      }
      const result = pal.bootstrap.clone(resolvedRemote, targetDir, { cwd: globals.workingDir ?? process.cwd() });
      if (result.status !== 0) {
        throw new SodaError({
          sdMessage: `sd clone: could not clone '${resolvedRemote}' to '${targetDir}': ${result.stderr.trim() || "git clone failed."}`,
        });
      }
      // Adopt the freshly cloned repo through the one workspace-creation
      // mechanism so the clone lands with a complete .sd (id + meta + interlock).
      await initializeOrAdopt(targetDir, { homeDir: globals.host?.homeDir?.() });
      return structured("clone", { repoRoot: targetDir, remoteUrl: resolvedRemote, remote: "origin", branch: "main" });
    });
  };
}
