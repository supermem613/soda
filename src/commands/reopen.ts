import type { SdGlobalOpts } from "../domain/types.js";
import { runCommand } from "../runtime.js";
import { assignFiles } from "./assign.js";

export function registerReopen(globals: SdGlobalOpts) {
  return async (files: string[], cmdOpts: { c?: string; d?: string }) => {
    return runCommand("reopen", globals, async (ctx) => assignFiles(ctx, files, { c: cmdOpts.c, d: cmdOpts.d }));
  };
}
