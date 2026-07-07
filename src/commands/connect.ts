import path from "node:path";
import type { SdGlobalOpts } from "../domain/types.js";
import { structured } from "../domain/StructuredResult.js";
import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";
import { runGlobalCommand } from "../runtime.js";
import { initializeOrAdopt } from "../workspace/initialize.js";
import { invocationWorkingDir, resolveRepoWorktreePath } from "./pathPolicy.js";

function resolveTarget(globals: SdGlobalOpts, targetPath?: string): string {
  return resolveRepoWorktreePath(invocationWorkingDir(globals), targetPath ?? ".");
}

function resolveRemoteUrl(globals: SdGlobalOpts, remoteUrl: string): string {
  if (path.isAbsolute(remoteUrl) || /^[a-z][a-z0-9+.-]*:\/\//i.test(remoteUrl) || /^[^\\/]+@[^:]+:.+/.test(remoteUrl)) {
    return remoteUrl;
  }
  return resolveRepoWorktreePath(invocationWorkingDir(globals), remoteUrl);
}

export function registerConnect(globals: SdGlobalOpts) {
  return async (remoteUrl: string, targetPath?: string) => {
    return runGlobalCommand("connect", globals, async () => {
      if (!remoteUrl || remoteUrl.trim() === "") {
        throw new SodaError({
          sdMessage: "sd connect: a remote URL is required.",
        });
      }
      const resolvedRemote = resolveRemoteUrl(globals, remoteUrl);
      const targetDir = resolveTarget(globals, targetPath);
      const result = pal.bootstrap.connect(resolvedRemote, targetDir, { cwd: targetDir });
      if (result.status !== 0) {
        throw new SodaError({
          sdMessage: `sd connect: could not connect '${targetDir}' to '${resolvedRemote}': ${result.stderr.trim() || "git remote connect failed."}`,
        });
      }
      // Adopt the connected repo through the one workspace-creation mechanism so
      // it lands with a complete .sd (id + meta + interlock).
      await initializeOrAdopt(targetDir, { homeDir: globals.host?.homeDir?.() });
      return structured("connect", { repoRoot: targetDir, remoteUrl: resolvedRemote, remote: "origin", branch: "main" });
    });
  };
}
