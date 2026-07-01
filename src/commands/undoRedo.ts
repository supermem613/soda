import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { runMutatingCommand } from "../runtime.js";
import { redoLast, undoLast } from "../blackbox/undo.js";

export function registerUndo(globals: SdGlobalOpts) {
  return async () => runMutatingCommand("undo", globals, "undoing last sd operation", async (ctx) => {
    const op = await undoLast(ctx);
    return new StructuredResult("undo", {
      eventId: op.eventId,
      command: op.command,
      status: op.status,
      worktree: op.worktree,
      redoneBy: "sd redo",
    });
  });
}

export function registerRedo(globals: SdGlobalOpts) {
  return async () => runMutatingCommand("redo", globals, "redoing last sd operation", async (ctx) => {
    const op = await redoLast(ctx);
    return new StructuredResult("redo", {
      eventId: op.eventId,
      command: op.command,
      status: op.status,
      worktree: op.worktree,
      undoneBy: "sd undo",
    });
  });
}
