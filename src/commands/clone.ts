import { fs } from "../platform/hostFs.js";
import path from "node:path";
import type { SdGlobalOpts } from "../domain/types.js";
import { structured } from "../domain/StructuredResult.js";
import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";
import { runGlobalCommand } from "../runtime.js";
import { initializeOrAdopt } from "../workspace/initialize.js";
import { invocationWorkingDir, resolveRepoWorktreePath } from "./pathPolicy.js";

function resolveTarget(globals: SdGlobalOpts, targetPath: string): string {
  return resolveRepoWorktreePath(invocationWorkingDir(globals), targetPath);
}

function resolveRemoteUrl(globals: SdGlobalOpts, remoteUrl: string): string {
  if (path.isAbsolute(remoteUrl) || /^[a-z][a-z0-9+.-]*:\/\//i.test(remoteUrl) || /^[^\\/]+@[^:]+:.+/.test(remoteUrl)) {
    return remoteUrl;
  }
  return resolveRepoWorktreePath(invocationWorkingDir(globals), remoteUrl);
}

function deriveTargetFromRemote(globals: SdGlobalOpts, remoteUrl: string): string | undefined {
  const resolvedRemote = resolveRemoteUrl(globals, remoteUrl);
  const normalizedRemote = resolvedRemote.replace(/[\\/]+$/, "");
  const withoutScpHost = normalizedRemote.replace(/^[^@]+@[^:]+:/, "");
  const targetName = withoutScpHost
    .replace(/^[a-z][a-z0-9+.-]*:\/\/[^/]+/i, "")
    .split(/[\\/]/)
    .filter(Boolean)
    .pop();
  if (!targetName) {
    return undefined;
  }
  const humanishName = targetName.replace(/\.git$/i, "");
  return humanishName.trim() === "" ? undefined : humanishName;
}

export function registerClone(globals: SdGlobalOpts) {
  return async (remoteUrl: string, targetPath?: string) => {
    return runGlobalCommand("clone", globals, async () => {
      if (!remoteUrl || remoteUrl.trim() === "") {
        throw new SodaError({
          sdMessage: "sd clone: a remote URL is required.",
        });
      }
      const resolvedRemote = resolveRemoteUrl(globals, remoteUrl);
      let targetDir: string;
      if (targetPath === undefined) {
        const derivedTarget = deriveTargetFromRemote(globals, remoteUrl);
        if (!derivedTarget) {
          throw new SodaError({
            sdMessage: `sd clone: could not derive a target path from '${resolvedRemote}'. Please provide an explicit path.`,
          });
        }
        targetDir = resolveTarget(globals, derivedTarget);
      } else if (!targetPath || targetPath.trim() === "") {
        throw new SodaError({
          sdMessage: "sd clone: a target path is required.",
        });
      } else {
        targetDir = resolveTarget(globals, targetPath);
      }
      if (fs.existsSync(targetDir)) {
        throw new SodaError({
          sdMessage: `sd clone: target path '${targetDir}' already exists.`,
          hint: "Choose a path that does not already exist.",
        });
      }
      const result = pal.bootstrap.clone(resolvedRemote, targetDir, { cwd: invocationWorkingDir(globals) });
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
