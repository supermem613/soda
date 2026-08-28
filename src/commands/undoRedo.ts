import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { runMutatingCommand } from "../runtime.js";
import { redoLast, undoLast, type UndoHistoryMoveOutcome } from "../journal/undo.js";
import { productionHost } from "../platform/host.js";
import type { JsonObject } from "../domain/json.js";
import { isObjectOrNull, isRuntimeFunction, isRuntimeString } from "../domain/runtime-type.js";

type ParseUndoRedoArgsResultContract = { eventId: string; dryRun: boolean };
function parseUndoRedoArgs(args: unknown[]): ParseUndoRedoArgsResultContract {
  const commandLike = /* SAFETY: asserted as { opts?: () => JsonObject } | undefined. */ args[1] as { opts?: () => JsonObject } | undefined;
  const opts = /* SAFETY: asserted as JsonObject | undefined. */ (commandLike && isRuntimeFunction(commandLike.opts) ? commandLike.opts() : args[1]) as JsonObject | undefined;
  const dryRun = opts?.dryRun === true;

  const first = args[0];
  if (isRuntimeString(first)) {
    return { eventId: first, dryRun };
  }
  if (first && isObjectOrNull(first) && !Array.isArray(first)) {
    type AssertionContract = { eventId?: unknown };
    const candidate = (/* SAFETY: asserted as AssertionContract. */ first as AssertionContract).eventId;
    if (isRuntimeString(candidate)) {
      return { eventId: candidate, dryRun };
    }
  }
  if (Array.isArray(first) && isRuntimeString(first[0])) {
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

/**
 * Tell the user their drift moved and how to bring it back.
 *
 * `sd redo` restores the stash rather than the operation's after image, so the
 * drift returns with it. That makes this a routine notice rather than a warning
 * about lost work, but it must still name the exact command, because the files
 * have visibly left the workspace.
 */
function reportStashedDrift(globals: SdGlobalOpts, verb: string, op: UndoHistoryMoveOutcome): void {
  if (!op.stash) {
    return;
  }
  const inverse = verb === "undo" ? "redo" : "undo";
  (globals.host ?? productionHost).err(
    `soda: ${verb} set aside workspace changes that were not part of ${op.command}. `
    + `Run sd ${inverse} ${op.eventId} to bring them back.\n`,
  );
}

export function registerUndo(globals: SdGlobalOpts) {
  return async (...args: unknown[]) => {
    const { eventId, dryRun } = parseUndoRedoArgs(args);
    return runMutatingCommand("undo", globals, "undoing last sd operation", async (ctx) => {
      const op = await undoLast(ctx, requireEventId(eventId, "undo"), dryRun);
      reportStashedDrift(globals, "undo", op);
      return new StructuredResult("undo", {
        eventId: op.eventId,
        command: op.command,
        status: op.status,
        worktree: op.worktree,
        dryRun,
        stashedWorkspaceChanges: op.stash?.rel ?? null,
        wouldStashWorkspaceChanges: op.wouldStashDrift === true,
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
        restoredWorkspaceChanges: op.stash?.rel ?? null,
        wouldStashWorkspaceChanges: op.wouldStashDrift === true,
        undoneBy: "sd undo",
      });
    });
  };
}
