import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { runMutatingCommand } from "../runtime.js";
import { redoLast, undoLast } from "../journal/undo.js";
import { productionHost } from "../platform/host.js";

function parseUndoRedoArgs(args: unknown[]): { eventId: string; dryRun: boolean } {
  const commandLike = args[1] as { opts?: () => Record<string, unknown> } | undefined;
  const opts = (commandLike && typeof commandLike.opts === "function" ? commandLike.opts() : args[1]) as Record<string, unknown> | undefined;
  const dryRun = opts?.dryRun === true;

  const first = args[0];
  if (typeof first === "string") {
    return { eventId: first, dryRun };
  }
  if (first && typeof first === "object" && !Array.isArray(first)) {
    const candidate = (first as { eventId?: unknown }).eventId;
    if (typeof candidate === "string") {
      return { eventId: candidate, dryRun };
    }
  }
  if (Array.isArray(first) && typeof first[0] === "string") {
    return { eventId: first[0], dryRun };
  }
  return { eventId: "", dryRun };
}

function requireEventId(eventId: string, verb: string): string {
  if (!eventId) {
    throw new SodaError({ sdMessage: `soda: ${verb} requires an eventId positional argument.` });
  }
  return eventId;
}

export function registerUndo(globals: SdGlobalOpts) {
  return async (...args: unknown[]) => {
    const { eventId, dryRun } = parseUndoRedoArgs(args);
    return runMutatingCommand("undo", globals, "undoing last sd operation", async (ctx) => {
      const op = await undoLast(ctx, requireEventId(eventId, "undo"), dryRun);
      return new StructuredResult("undo", {
        eventId: op.eventId,
        command: op.command,
        status: op.status,
        worktree: op.worktree,
        dryRun,
        redoneBy: "sd redo",
      });
    });
  };
}

export function registerRedo(globals: SdGlobalOpts) {
  return async (...args: unknown[]) => {
    const { eventId, dryRun } = parseUndoRedoArgs(args);
    return runMutatingCommand("redo", globals, "redoing last sd operation", async (ctx) => {
      const op = await redoLast(ctx, requireEventId(eventId, "redo"), dryRun);
      if (op.cleanupReason) {
        (globals.host ?? productionHost).err(`soda: warning: redo completed but ${op.cleanupReason}\n`);
      }
      return new StructuredResult("redo", {
        eventId: op.eventId,
        command: op.command,
        status: op.status,
        worktree: op.worktree,
        dryRun,
        undoneBy: "sd undo",
      });
    });
  };
}
