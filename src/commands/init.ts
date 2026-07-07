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

export function registerInit(globals: SdGlobalOpts) {
  return async (targetPath?: string) => {
    return runGlobalCommand("init", globals, async () => {
      const targetDir = resolveTarget(globals, targetPath);
      const result = pal.bootstrap.init(targetDir, { cwd: globals.workingDir ?? process.cwd() });
      if (result.status !== 0) {
        throw new SodaError({
          sdMessage: `sd init: could not initialize '${targetDir}': ${result.stderr.trim() || "git init failed."}`,
        });
      }
      // The single mechanism that creates the .sd workspace: init defers all
      // workspace creation to initializeOrAdopt after git init succeeds.
      await initializeOrAdopt(targetDir, { homeDir: globals.host?.homeDir?.() });
      return structured("init", { repoRoot: targetDir, branch: "main" });
    });
  };
}
