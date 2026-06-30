import { runMutatingCommand } from "../runtime.js";
import { SodaError } from "../errors.js";
import { revertSubmittedChange } from "./revertChange.js";
import type { SdGlobalOpts } from "../domain/types.js";

/**
 * sd undo <cl> [-f] — undo a previously submitted changelist by opening
 * the affected files in a NEW pending CL with inverse actions.
 */
export function registerUndo(globals: SdGlobalOpts) {
  return async (cl: string | undefined, cmdOpts: { f?: boolean }) => {
    return runMutatingCommand("undo", globals, "undoing a change", async (ctx) => {
      if (!cl) {
        throw new SodaError({
          sdMessage: "Usage: sd undo <change> [-f]",
          hint: "Pass the changelist number to undo.",
        });
      }

      return revertSubmittedChange(ctx, cl, cmdOpts, "undo");
    });
  };
}
