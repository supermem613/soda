import type { VdiffRecord } from "../review/records.js";
import { isRuntimeString } from "../domain/runtime-type.js";

export type TdiffMutationCommand =
  | "assign"
  | "chunk"
  | "revert"
  | "revertCl"
  | "submitCl"
  | "resolveTakeRef"
  | "resolveTakeChunk";

export interface TdiffActionInput {
  cl?: string;
  line?: string;
  regionRef?: string;
  sourceToken?: string;
  ref?: string;
  chunk?: string;
}

export function tdiffActionRequiresConfirmation(command: TdiffMutationCommand): boolean {
  return command !== "assign" && command !== "chunk";
}

export function buildTdiffAction(
  command: TdiffMutationCommand,
  selected: VdiffRecord,
  input: TdiffActionInput,
) {
  if (selected.readOnly === true) {
    throw new Error("selected review record is read-only; mutations are unavailable");
  }
  const file = requiredString(selected.path, "selected file path");
  switch (command) {
    case "assign":
      return { action: "assign", files: [file], cl: requiredString(input.cl, "changelist") };
    case "chunk": {
      const inputHasRegionIdentity = input.regionRef !== undefined || input.sourceToken !== undefined;
      const regionRef = inputHasRegionIdentity
        ? input.regionRef
        : isRuntimeString(selected.regionRef) && selected.regionRef.trim() ? selected.regionRef : undefined;
      const sourceToken = inputHasRegionIdentity
        ? input.sourceToken
        : isRuntimeString(selected.sourceToken) && selected.sourceToken.trim() ? selected.sourceToken : undefined;
      if (regionRef !== undefined || sourceToken !== undefined) {
        return {
          action: "chunk",
          file,
          cl: requiredString(input.cl, "changelist"),
          regionRef: requiredString(regionRef, "region reference"),
          sourceToken: requiredString(sourceToken, "source token"),
        };
      }
      const line = Number.parseInt(requiredString(input.line, "line"), 10);
      if (!Number.isInteger(line) || line <= 0) {
        throw new Error("line must be a positive integer");
      }
      return { action: "chunk", file, cl: requiredString(input.cl, "changelist"), line };
    }
    case "revert":
      return { action: "revert", files: [file] };
    case "revertCl":
      return { action: "revertCl", cl: requiredString(selected.cl, "selected changelist") };
    case "submitCl":
      return { action: "submitCl", cl: requiredString(selected.cl, "selected changelist") };
    case "resolveTakeRef":
      return { action: "resolveTakeRef", path: file, ref: requiredString(input.ref, "reference") };
    case "resolveTakeChunk":
      return {
        action: "resolveTakeChunk",
        path: file,
        chunk: requiredString(input.chunk, "chunk"),
        ref: requiredString(input.ref, "reference"),
      };
  }
}

function requiredString<TUnparsed>(value: TUnparsed, name: string): string {
  if (!isRuntimeString(value) || value.trim() === "") {
    throw new Error(`${name} is required`);
  }
  return value.trim();
}
