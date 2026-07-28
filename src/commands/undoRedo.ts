import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { runMutatingCommand } from "../runtime.js";
import { redoLast, undoLast, type UndoHistoryMoveOutcome } from "../journal/undo.js";
import { productionHost } from "../platform/host.js";

function parseUndoRedoArgs(args: unknown[]): { eventId: string; dryRun: boolean; stashWorkspaceChanges: boolean } {
  const commandLike = args[1] as { opts?: () => Record<string, unknown> } | undefined;
  const opts = (commandLike && typeof commandLike.opts === "function" ? commandLike.opts() : args[1]) as Record<string, unknown> | undefined;
  const dryRun = opts?.dryRun === true;
  const stashWorkspaceChanges = opts?.stashWorkspaceChanges === true;

  const first = args[0];
  if (typeof first === "string") {
    return { eventId: first, dryRun, stashWorkspaceChanges };
  }
  if (first && typeof first === "object" && !Array.isArray(first)) {
    const candidate = (first as { eventId?: unknown }).eventId;
    if (typeof candidate === "string") {
      return { eventId: candidate, dryRun, stashWorkspaceChanges };
    }
  }
  if (Array.isArray(first) && typeof first[0] === "string") {
    return { eventId: first[0], dryRun, stashWorkspaceChanges };
  }
  return { eventId: "", dryRun, stashWorkspaceChanges };
}

function requireEventId(eventId: string, verb: string): string {
  if (!eventId) {
    throw new SodaError({ sdMessage: `soda: ${verb} requires an eventId positional argument.` });
  }
  return eventId;
}

/**
 * Tell the user where drift went. Nothing else in sd reads this stash back, so
 * naming the exact directory is the whole recovery path and the message must not
 * imply a command exists to replay it. The stash is reachable only while the
 * operation stays in the undo or redo history, and any later command that
 * records an undo entry clears the redo stack, so the message has to push the
 * user to act now rather than promise durable safekeeping.
 */
function warnStashedDrift(globals: SdGlobalOpts, verb: string, op: UndoHistoryMoveOutcome): void {
  if (!op.stash) {
    return;
  }
  (globals.host ?? productionHost).err(
    `soda: warning: ${verb} set aside workspace changes that were not part of ${op.command}. `
    + `Copy anything you still need out of .sd/journal/${op.stash.rel} now: `
    + `a later command that records an undo entry makes it reclaimable.\n`,
  );
}

export function registerUndo(globals: SdGlobalOpts) {
  return async (...args: unknown[]) => {
    const { eventId, dryRun, stashWorkspaceChanges } = parseUndoRedoArgs(args);
    return runMutatingCommand("undo", globals, "undoing last sd operation", async (ctx) => {
      const op = await undoLast(ctx, requireEventId(eventId, "undo"), dryRun, stashWorkspaceChanges);
      warnStashedDrift(globals, "undo", op);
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
    const { eventId, dryRun, stashWorkspaceChanges } = parseUndoRedoArgs(args);
    return runMutatingCommand("redo", globals, "redoing last sd operation", async (ctx) => {
      const op = await redoLast(ctx, requireEventId(eventId, "redo"), dryRun, stashWorkspaceChanges);
      if (op.cleanupReason) {
        (globals.host ?? productionHost).err(`soda: warning: redo completed but ${op.cleanupReason}\n`);
      }
      warnStashedDrift(globals, "redo", op);
      return new StructuredResult("redo", {
        eventId: op.eventId,
        command: op.command,
        status: op.status,
        worktree: op.worktree,
        dryRun,
        stashedWorkspaceChanges: op.stash?.rel ?? null,
        wouldStashWorkspaceChanges: op.wouldStashDrift === true,
        undoneBy: "sd undo",
      });
    });
  };
}
