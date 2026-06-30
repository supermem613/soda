import path from "node:path";
import type { SdGlobalOpts } from "../domain/types.js";
import { structured } from "../domain/StructuredResult.js";
import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";
import { runGlobalCommand } from "../runtime.js";

function resolveTarget(globals: SdGlobalOpts, targetPath?: string): string {
  return path.resolve(globals.workingDir ?? process.cwd(), targetPath ?? ".");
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
      return structured("init", { repoRoot: targetDir, branch: "main" });
    });
  };
}
