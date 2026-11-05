import { createOwnershipCheckpoint, type OwnershipBaseIdentity, type OwnershipCheckpoint, type OwnershipRegion, type TextOwnershipCheckpoint } from "./checkpoint.js";
import { projectCheckpointOwnership, type OwnershipResolution } from "./ownership.js";
import { splitLines } from "./lines.js";
import { SodaError } from "../errors.js";

export interface OwnershipConsumption {
  sourceToken: string;
  beforeCheckpoint: TextOwnershipCheckpoint;
  afterCheckpoint: TextOwnershipCheckpoint | null;
  originalEvidence?: OwnershipCheckpoint;
  base: Buffer;
  work: Buffer;
}

export function prepareOwnershipConsumption(
  resolution: OwnershipResolution,
  cl: string,
  mode: "submit" | "revert",
  afterBaseIdentity: OwnershipBaseIdentity = resolution.baseIdentity,
  archive?: string,
): OwnershipConsumption {
  if (resolution.regions === null) {
    throw new SodaError({ code: "OWNERSHIP_UNRESOLVED", sdMessage: `Ownership bounds are unresolved for ${resolution.path}.` });
  }
  projectCheckpointOwnership(resolution, cl, mode === "submit" ? "include" : "exclude");
  const beforeData: Omit<TextOwnershipCheckpoint, "revision"> = {
    kind: "text", baseIdentity: resolution.baseIdentity, base: resolution.base.toString("base64"),
    work: resolution.work.toString("base64"), regions: structuredClone(resolution.regions),
  };
  const previous = resolution.status === "resolved" ? resolution.nextCheckpoint : resolution.previous;
  const pointer = archive ?? previous.archive;
  if (pointer !== undefined) {
    beforeData.archive = pointer;
  }
  const beforeCheckpoint = textCheckpoint(beforeData);
  const baseLines = splitLines(resolution.base);
  const workLines = splitLines(resolution.work);
  const baseParts: Buffer[] = [];
  const workParts: Buffer[] = [];
  const regions: OwnershipRegion[] = [];
  let baseStart = 0;
  let workStart = 0;
  for (const region of resolution.regions) {
    let before = baseLines.slice(region.baseStart, region.baseStart + region.baseLines);
    let after = workLines.slice(region.workStart, region.workStart + region.workLines);
    const consumed = region.kind === "edit" && region.cl === cl;
    if (consumed) {
      if (mode === "submit") {
        before = after;
      } else {
        after = before;
      }
    }
    baseParts.push(Buffer.concat(before));
    workParts.push(Buffer.concat(after));
    if (before.length + after.length > 0) {
      const span = { id: region.id, baseStart, baseLines: before.length, workStart, workLines: after.length };
      regions.push(consumed || region.kind === "keep" ? { ...span, kind: "keep" }
        : region.kind === "edit" ? { ...span, kind: "edit", cl: region.cl }
          : { ...span, kind: "unresolved", claims: structuredClone(region.claims) });
    }
    baseStart += before.length;
    workStart += after.length;
  }
  const base = Buffer.concat(baseParts);
  const work = Buffer.concat(workParts);
  const afterCheckpoint = regions.some((region) => region.kind !== "keep") ? textCheckpoint({
    ...beforeData, baseIdentity: mode === "submit" ? afterBaseIdentity : resolution.baseIdentity,
    base: base.toString("base64"), work: work.toString("base64"), regions,
  }) : null;
  const result: OwnershipConsumption = { sourceToken: resolution.sourceToken, beforeCheckpoint, afterCheckpoint, base, work };
  if (resolution.status === "unresolved") {
    result.originalEvidence = structuredClone(resolution.previous);
  }
  return result;
}

function textCheckpoint(data: Omit<TextOwnershipCheckpoint, "revision">): TextOwnershipCheckpoint {
  const checkpoint = createOwnershipCheckpoint(data);
  if (checkpoint.kind !== "text") {
    throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: "Prepared text consumption produced an opaque checkpoint." });
  }
  return checkpoint;
}
