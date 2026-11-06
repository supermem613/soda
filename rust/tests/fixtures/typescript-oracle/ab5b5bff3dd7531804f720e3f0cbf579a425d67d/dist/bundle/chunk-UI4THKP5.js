import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  DEFAULT_CL
} from "./chunk-EV4QPXXP.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  isRuntimeString
} from "./chunk-2XO6535U.js";

// src/workspace/resolveOperand.ts
function nonEmptyPendingCls(pending) {
  return Object.entries(pending.changelists).filter(([, ch]) => (ch?.files?.length ?? 0) > 0).map(([cl]) => cl).sort((a, b) => a.localeCompare(b));
}
function resolvePendingClOperand(raw, pending, opts = {}) {
  const explicit = isRuntimeString(raw) ? raw.trim() : "";
  if (explicit.length > 0) {
    return { cl: explicit, inferred: false };
  }
  const nonEmpty = nonEmptyPendingCls(pending);
  const defaultFiles = pending.changelists[DEFAULT_CL]?.files?.length ?? 0;
  if (defaultFiles > 0) {
    return { cl: DEFAULT_CL, inferred: true };
  }
  if (nonEmpty.length === 1) {
    return { cl: nonEmpty[0], inferred: true };
  }
  const command = opts.commandHint ?? "the command";
  if (nonEmpty.length === 0) {
    throw new SodaError({
      sdMessage: "soda: no non-empty pending changelist to use.",
      hint: `Open files first, or pass an explicit changelist (for example '${command} default').`
    });
  }
  throw new SodaError({
    sdMessage: `soda: ambiguous pending changelist; candidates: ${nonEmpty.join(", ")}.`,
    hint: `Pass one explicitly, for example: ${nonEmpty.map((cl) => `${command} ${cl}`).join(" | ")}.`
  });
}
function resolveShelfOperand(raw, shelves, opts = {}) {
  const explicit = isRuntimeString(raw) ? raw.trim() : "";
  if (explicit.length > 0) {
    return { id: explicit, inferred: false };
  }
  const ids = shelves.map((entry) => entry.id).filter((id) => id.length > 0);
  if (ids.length === 1) {
    return { id: ids[0], inferred: true };
  }
  const command = opts.commandHint ?? "sd shelf restore";
  if (ids.length === 0) {
    throw new SodaError({
      sdMessage: "soda: no shelf to restore.",
      hint: "Create one with 'sd shelf save' or pass an explicit shelf id."
    });
  }
  const sorted = [...ids].sort((a, b) => a.localeCompare(b));
  throw new SodaError({
    sdMessage: `soda: ambiguous shelf; candidates: ${sorted.join(", ")}.`,
    hint: `Pass one explicitly, for example: ${sorted.map((id) => `${command} ${id}`).join(" | ")}.`
  });
}

export {
  resolvePendingClOperand,
  resolveShelfOperand
};
