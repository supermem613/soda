import { DEFAULT_CL, isValidPendingClName } from "../domain/types.js";
import { createHash } from "node:crypto";
import { splitLines } from "./lines.js";
import { invalidPendingClName, SodaError } from "../errors.js";
import { z } from "zod";
import { createOwnershipCheckpoint, type OwnershipBaseIdentity, type OwnershipCheckpoint, type OwnershipClaim, type OwnershipRegion, type TextOwnershipCheckpoint } from "./checkpoint.js";
import { seedWholeFileOwnership, selectOwnershipRegions, type OwnershipResolution, type OwnershipSelector } from "./ownership.js";

export interface OwnershipAssignmentRequest {
  sourceToken: string;
  selector: OwnershipSelector | { kind: "whole-file" };
  cl: string;
}

interface AssignmentSource {
  sourceToken: string;
  path: string;
  depotPath: string;
  replacedClaims: OwnershipClaim[];
}

export type PreparedOwnershipAssignment = AssignmentSource & (
  | { status: "resolved"; checkpoint: TextOwnershipCheckpoint }
  | { status: "requires-evidence"; previous: OwnershipCheckpoint; baseIdentity: OwnershipBaseIdentity;
    base: string; work: string; regions: OwnershipRegion[] }
);

const fullSelectionDiagnostic = z.object({ fullSelection: z.string() }).passthrough();

export function composeOwnershipCheckpoints(
  live: TextOwnershipCheckpoint,
  incoming: TextOwnershipCheckpoint,
): TextOwnershipCheckpoint {
  if (live.base !== incoming.base || live.baseIdentity.digest !== incoming.baseIdentity.digest) {
    throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: "Shelf composition requires one current base." });
  }
  const patches = [live, incoming].map((checkpoint) => {
    const lines = splitLines(Buffer.from(checkpoint.work, "base64"));
    return checkpoint.regions.filter((region) => region.kind !== "keep").map((region) => ({
      region, bytes: Buffer.concat(lines.slice(region.workStart, region.workStart + region.workLines)),
    }));
  });
  const combined = [...patches[0]!];
  for (const patch of patches[1]!) {
    let restored = false;
    for (const prior of combined) {
      if (prior.region.id === patch.region.id && prior.region.kind === "edit" && patch.region.kind === "edit" &&
        prior.region.cl === patch.region.cl && prior.region.baseStart === patch.region.baseStart &&
        prior.region.baseLines === patch.region.baseLines && prior.bytes.equals(patch.bytes)) {
        restored = true;
        break;
      }
      const a = prior.region;
      const b = patch.region;
      const overlap = a.baseLines === 0
        ? a.baseStart >= b.baseStart && a.baseStart <= b.baseStart + b.baseLines
        : b.baseLines === 0
          ? b.baseStart >= a.baseStart && b.baseStart <= a.baseStart + a.baseLines
          : a.baseStart < b.baseStart + b.baseLines && b.baseStart < a.baseStart + a.baseLines;
      if (overlap) {
        throw new SodaError({
          code: "OWNERSHIP_UNRESOLVED",
          sdMessage: "Refusing shelf restore: shelved and live ownership overlap or share an edit anchor.",
          hint: "Keep the shelf and resolve the live ownership before restoring it. Force cannot replace sibling work.",
          detail: { code: "OWNERSHIP_UNRESOLVED" },
        });
      }
    }
    if (!restored) {
      combined.push(patch);
    }
  }
  combined.sort((left, right) => left.region.baseStart - right.region.baseStart);
  const base = splitLines(Buffer.from(live.base, "base64"));
  const regions: OwnershipRegion[] = [];
  const work: Buffer[] = [];
  let baseCursor = 0;
  let workCursor = 0;
  const keepUntil = (end: number) => {
    const length = end - baseCursor;
    if (length > 0) {
      regions.push({
        kind: "keep", id: createHash("sha256").update(JSON.stringify([live.baseIdentity, "shelf-keep", baseCursor, end])).digest("hex"),
        baseStart: baseCursor, baseLines: length, workStart: workCursor, workLines: length,
      });
      work.push(Buffer.concat(base.slice(baseCursor, end)));
      workCursor += length;
    }
    baseCursor = end;
  };
  for (const patch of combined) {
    keepUntil(patch.region.baseStart);
    regions.push({ ...patch.region, workStart: workCursor });
    work.push(patch.bytes);
    baseCursor += patch.region.baseLines;
    workCursor += patch.region.workLines;
  }
  keepUntil(base.length);
  const data: Omit<TextOwnershipCheckpoint, "revision"> = {
    kind: "text", baseIdentity: live.baseIdentity, base: live.base,
    work: Buffer.concat(work).toString("base64"), regions,
  };
  if (live.archive !== undefined) {
    data.archive = live.archive;
  }
  const checkpoint = createOwnershipCheckpoint(data);
  if (checkpoint.kind !== "text") {
    throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: "Shelf composition did not produce text ownership." });
  }
  return checkpoint;
}

function assignmentSelection(resolution: OwnershipResolution, request: OwnershipAssignmentRequest): OwnershipRegion[] {
  if (request.selector.kind === "whole-file") {
    return resolution.regions?.filter((region) => region.kind !== "keep") ?? [];
  }
  try {
    return selectOwnershipRegions(resolution, request.selector);
  } catch (error) {
    if (!(error instanceof SodaError) || error.code !== "OWNERSHIP_UNRESOLVED") {
      throw error;
    }
    const diagnostic = fullSelectionDiagnostic.safeParse(error.detail);
    if (!diagnostic.success) {
      throw error;
    }
    const fullSelection = diagnostic.data.fullSelection;
    const args = request.cl === DEFAULT_CL ? ["-d", fullSelection] : ["-c", request.cl, fullSelection];
    const option = request.cl === DEFAULT_CL ? "-d" : `-c ${request.cl}`;
    throw new SodaError({
      code: error.code, sdMessage: error.sdMessage, exitCode: error.exitCode,
      hint: `Run 'sd chunk ${option} "${fullSelection}"'. This replaces the listed prior claims for the complete component.`,
      detail: { ...diagnostic.data, repair: { command: "chunk", args } },
    });
  }
}

function regionClaims(regions: readonly OwnershipRegion[]): OwnershipClaim[] {
  return regions.flatMap((region): OwnershipClaim[] =>
    region.kind === "edit" ? [{ id: region.id, cl: region.cl }] : region.kind === "unresolved" ? structuredClone(region.claims) : []);
}

export function prepareOwnershipAssignment(
  resolution: OwnershipResolution,
  request: OwnershipAssignmentRequest,
): PreparedOwnershipAssignment {
  if (request.sourceToken !== resolution.sourceToken) {
    throw new SodaError({
      code: "OWNERSHIP_CHANGED",
      sdMessage: `soda: ownership changed for ${resolution.path}.`,
      hint: "Read the current file ownership and select the region again before retrying.",
      detail: { code: "OWNERSHIP_CHANGED", path: resolution.path,
        sourceToken: resolution.sourceToken, expectedSourceToken: request.sourceToken },
    });
  }
  if (!isValidPendingClName(request.cl)) {
    throw invalidPendingClName(request.cl);
  }
  const selectedRegions = assignmentSelection(resolution, request);
  const selected = new Set(selectedRegions.map((region) => region.id));
  if (selected.size === 0 && request.selector.kind === "range") {
    throw new SodaError({
      sdMessage: `soda: no changed lines in ${resolution.path} within ${request.selector.start}-${request.selector.end}.`,
    });
  }
  const source: AssignmentSource = {
    sourceToken: resolution.sourceToken, path: resolution.path, depotPath: resolution.depotPath,
    replacedClaims: regionClaims(selectedRegions),
  };
  if (resolution.regions === null) {
    if (request.selector.kind !== "whole-file" || resolution.status !== "unresolved") {
      throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: "Ownership selection did not provide bounded regions." });
    }
    const previous = resolution.previous;
    return { ...source, status: "resolved", checkpoint: seedWholeFileOwnership(resolution, request.cl),
      replacedClaims: previous.kind === "text" ? regionClaims(previous.regions) : structuredClone(previous.claims) };
  }
  const regions = resolution.regions.map((region): OwnershipRegion => {
    if (!selected.has(region.id)) {
      return structuredClone(region);
    }
    const { id, baseStart, baseLines, workStart, workLines } = region;
    return { id, baseStart, baseLines, workStart, workLines, kind: "edit", cl: request.cl };
  });
  if (regions.some((region) => region.kind === "unresolved")) {
    if (resolution.status !== "unresolved") {
      throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: "Ambiguous ownership has no prior evidence." });
    }
    // A current ambiguous tape cannot replace its prior evidence. The transition
    // writer must archive that evidence before publishing this candidate.
    return { ...source, status: "requires-evidence", previous: structuredClone(resolution.previous),
      baseIdentity: { ...resolution.baseIdentity }, base: resolution.base.toString("base64"),
      work: resolution.work.toString("base64"), regions };
  }
  const checkpoint = createOwnershipCheckpoint({
    kind: "text", baseIdentity: resolution.baseIdentity, base: resolution.base.toString("base64"),
    work: resolution.work.toString("base64"), regions,
  });
  if (checkpoint.kind !== "text") {
    throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: "Ownership assignment did not produce a text checkpoint." });
  }
  return { ...source, status: "resolved", checkpoint };
}
