import { runCommand } from "../runtime.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { executeDefaultStreamRepair, previewDefaultStreamRepair } from "./reconcileShared.js";

export function registerRepair(globals: SdGlobalOpts) {
  return async (_branch: string | undefined, cmdOpts: { preview?: boolean; publish?: boolean }) => {
    return runCommand("repair", globals, async (ctx) => {
      if (cmdOpts.preview) {
        return previewDefaultStreamRepair(ctx, { publish: !!cmdOpts.publish, preview: true, label: "repair" });
      }
      return executeDefaultStreamRepair(ctx, { publish: !!cmdOpts.publish, preview: false, label: "repair" });
    });
  };
}
