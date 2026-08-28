import { DEFAULT_CL, type PendingState } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { isRuntimeString } from "../domain/runtime-type.js";

export interface ResolvedPendingCl {
  cl: string;
  inferred: boolean;
}

export interface ResolvedShelfId {
  id: string;
  inferred: boolean;
}

function nonEmptyPendingCls(pending: PendingState): string[] {
  return Object.entries(pending.changelists)
    .filter(([, ch]) => (ch?.files?.length ?? 0) > 0)
    .map(([cl]) => cl)
    .sort((a, b) => a.localeCompare(b));
}

/**
 * Resolve an optional pending-changelist operand.
 *
 * Explicit values always win. When omitted: prefer a non-empty default CL,
 * otherwise the sole non-empty pending CL, otherwise refuse with candidates.
 */
export function resolvePendingClOperand(
  raw: string | undefined,
  pending: PendingState,
  opts: { commandHint?: string } = {},
): ResolvedPendingCl {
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
    return { cl: nonEmpty[0]!, inferred: true };
  }

  const command = opts.commandHint ?? "the command";
  if (nonEmpty.length === 0) {
    throw new SodaError({
      sdMessage: "soda: no non-empty pending changelist to use.",
      hint: `Open files first, or pass an explicit changelist (for example '${command} default').`,
    });
  }

  throw new SodaError({
    sdMessage: `soda: ambiguous pending changelist; candidates: ${nonEmpty.join(", ")}.`,
    hint: `Pass one explicitly, for example: ${nonEmpty.map((cl) => `${command} ${cl}`).join(" | ")}.`,
  });
}

/**
 * Resolve an optional shelf id operand.
 *
 * Explicit values always win. When omitted: use the sole shelf, otherwise refuse.
 */
export function resolveShelfOperand(
  raw: string | undefined,
  shelves: readonly { id: string }[],
  opts: { commandHint?: string } = {},
): ResolvedShelfId {
  const explicit = isRuntimeString(raw) ? raw.trim() : "";
  if (explicit.length > 0) {
    return { id: explicit, inferred: false };
  }

  const ids = shelves.map((entry) => entry.id).filter((id) => id.length > 0);
  if (ids.length === 1) {
    return { id: ids[0]!, inferred: true };
  }

  const command = opts.commandHint ?? "sd shelf restore";
  if (ids.length === 0) {
    throw new SodaError({
      sdMessage: "soda: no shelf to restore.",
      hint: "Create one with 'sd shelf save' or pass an explicit shelf id.",
    });
  }

  const sorted = [...ids].sort((a, b) => a.localeCompare(b));
  throw new SodaError({
    sdMessage: `soda: ambiguous shelf; candidates: ${sorted.join(", ")}.`,
    hint: `Pass one explicitly, for example: ${sorted.map((id) => `${command} ${id}`).join(" | ")}.`,
  });
}
