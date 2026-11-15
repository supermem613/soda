import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  redoLast,
  runMutatingCommand,
  undoLast
} from "./chunk-IPXSZ7BA.js";
import "./chunk-EV4QPXXP.js";
import "./chunk-25AFDZPO.js";
import "./chunk-3MS64B5W.js";
import "./chunk-5OFI3CXK.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  productionHost
} from "./chunk-AMUQ37X2.js";
import "./chunk-3HOS3ZNI.js";
import {
  StructuredResult
} from "./chunk-RV4J47W2.js";
import {
  isObjectOrNull,
  isRuntimeFunction,
  isRuntimeString
} from "./chunk-2XO6535U.js";
import "./chunk-T22NTAT5.js";
import "./chunk-HXGHUAAV.js";

// src/commands/undoRedo.ts
function parseUndoRedoArgs(args) {
  const commandLike = (
    /* SAFETY: asserted as { opts?: () => JsonObject } | undefined. */
    args[1]
  );
  const opts = (
    /* SAFETY: asserted as JsonObject | undefined. */
    commandLike && isRuntimeFunction(commandLike.opts) ? commandLike.opts() : args[1]
  );
  const dryRun = opts?.dryRun === true;
  const first = args[0];
  if (isRuntimeString(first)) {
    return { eventId: first, dryRun };
  }
  if (first && isObjectOrNull(first) && !Array.isArray(first)) {
    const candidate = (
      /* SAFETY: asserted as AssertionContract. */
      first.eventId
    );
    if (isRuntimeString(candidate)) {
      return { eventId: candidate, dryRun };
    }
  }
  if (Array.isArray(first) && isRuntimeString(first[0])) {
    return { eventId: first[0], dryRun };
  }
  return { eventId: "", dryRun };
}
function requireEventId(eventId, verb) {
  if (!eventId) {
    throw new SodaError({ sdMessage: `soda: ${verb} requires an eventId positional argument.` });
  }
  return eventId;
}
function reportStashedDrift(globals, verb, op) {
  if (!op.stash) {
    return;
  }
  const inverse = verb === "undo" ? "redo" : "undo";
  (globals.host ?? productionHost).err(
    `soda: ${verb} set aside workspace changes that were not part of ${op.command}. Run sd ${inverse} ${op.eventId} to bring them back.
`
  );
}
function registerUndo(globals) {
  return async (...args) => {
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
        redoneBy: "sd redo"
      });
    });
  };
}
function registerRedo(globals) {
  return async (...args) => {
    const { eventId, dryRun } = parseUndoRedoArgs(args);
    return runMutatingCommand("redo", globals, "redoing last sd operation", async (ctx) => {
      const op = await redoLast(ctx, requireEventId(eventId, "redo"), dryRun);
      if (op.cleanupReason) {
        (globals.host ?? productionHost).err(`soda: warning: redo completed but ${op.cleanupReason}
`);
      }
      return new StructuredResult("redo", {
        eventId: op.eventId,
        command: op.command,
        status: op.status,
        worktree: op.worktree,
        dryRun,
        restoredWorkspaceChanges: op.stash?.rel ?? null,
        wouldStashWorkspaceChanges: op.wouldStashDrift === true,
        undoneBy: "sd undo"
      });
    });
  };
}
export {
  registerRedo,
  registerUndo
};
