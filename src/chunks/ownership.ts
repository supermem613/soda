import crypto from "node:crypto";
import { DEFAULT_CL, type ChunkAssignment, type ChunkOwnership } from "../domain/types.js";
import { alignLines, alignLinesExact, type DiffSegment } from "./align.js";
import { materializeClBlob, materializeExcludingClBlob, type Region } from "./materialize.js";
import { createOwnershipCheckpoint, type OwnershipBaseIdentity, type OwnershipCheckpoint, type OwnershipClaim, type OwnershipRegion, type TextOwnershipCheckpoint } from "./checkpoint.js";
import { resolveWorkOwnership, transportBaseOwnership } from "./lineage.js";
import { splitLines } from "./lines.js";
import { SodaError } from "../errors.js";

export type { ChunkAssignment, ChunkOwnership } from "../domain/types.js";

export interface OwnershipInput {
  path: string;
  depotPath: string;
  pendingRevision: string;
  basis: OwnershipCheckpoint | { kind: "whole-file"; cl: string };
  baseIdentity: OwnershipBaseIdentity;
  base: Buffer;
  work: Buffer;
}

export interface OwnershipDiagnostic {
  regionId: string | null;
  reason: "work-ambiguous" | "base-overlap" | "base-ambiguous" | "unresolved-file";
  claims: OwnershipClaim[];
  extent: Pick<OwnershipRegion, "baseStart" | "baseLines" | "workStart" | "workLines"> | null;
}

interface OwnershipRead {
  path: string;
  depotPath: string;
  sourceToken: string;
  baseIdentity: OwnershipBaseIdentity;
  base: Buffer;
  work: Buffer;
}

export type OwnershipResolution = OwnershipRead & (
  | { status: "resolved"; regions: OwnershipRegion[]; nextCheckpoint: TextOwnershipCheckpoint }
  | { status: "unresolved"; regions: OwnershipRegion[] | null; previous: OwnershipCheckpoint; diagnostics: OwnershipDiagnostic[] }
);

export type OwnershipSelector = { kind: "region"; ref: string } | { kind: "range"; start: number; end: number };

export type CheckpointChunkView = Omit<ChunkView, "cl"> & {
  regionId: string;
  regionRef: string;
  sourceToken: string;
  displayRanges: Record<string, { worktreeStart: number; worktreeLines: number }>;
} & (
  | { status: "resolved"; cl: string }
  | { status: "unresolved"; claims: OwnershipClaim[] }
);

export function checkpointChunkViews(resolution: OwnershipResolution): CheckpointChunkView[] {
  if (resolution.regions === null) {
    unresolvedOwnership(resolution);
  }
  const offsets = new Map<string, number>();
  return resolution.regions.filter((region) => region.kind !== "keep").map((region, index): CheckpointChunkView => {
    let displayRanges: CheckpointChunkView["displayRanges"] = {};
    if (region.kind === "edit") {
      const offset = offsets.get(region.cl) ?? 0;
      displayRanges = { [region.cl]: { worktreeStart: region.baseStart + offset + 1, worktreeLines: region.workLines } };
      offsets.set(region.cl, offset + region.workLines - region.baseLines);
    }
    const view = {
      index, regionId: region.id, regionRef: ownershipRegionRef(resolution, region), sourceToken: resolution.sourceToken,
      worktreeStart: region.workStart + 1, worktreeLines: region.workLines,
      headStart: region.baseStart + 1, headLines: region.baseLines, displayRanges,
    };
    return region.kind === "edit" ? { ...view, status: "resolved", cl: region.cl }
      : { ...view, status: "unresolved", claims: structuredClone(region.claims) };
  });
}

export function ownershipRegionRef(resolution: OwnershipResolution, region: OwnershipRegion): string {
  return ownershipHash(JSON.stringify([resolution.sourceToken, region.id]));
}

export function selectOwnershipRegions(resolution: OwnershipResolution, selector: OwnershipSelector): OwnershipRegion[] {
  if (resolution.regions === null) {
    unresolvedOwnership(resolution);
  }
  if (selector.kind === "region") {
    const region = resolution.regions.find((item) => item.kind !== "keep" && ownershipRegionRef(resolution, item) === selector.ref);
    if (!region) {
      throw new SodaError({
        code: "OWNERSHIP_CHANGED",
        sdMessage: `soda: ownership selection changed for ${resolution.path}.`,
        hint: "Read the current regions and use their full region reference before retrying.",
        detail: { code: "OWNERSHIP_CHANGED", path: resolution.path, sourceToken: resolution.sourceToken, regionRef: selector.ref },
      });
    }
    return [region];
  }
  if (!Number.isSafeInteger(selector.start) || !Number.isSafeInteger(selector.end) ||
    selector.start < 1 || selector.end < selector.start) {
    throw new SodaError({ sdMessage: `soda: invalid line range ${selector.start}-${selector.end}.` });
  }
  const selected: OwnershipRegion[] = [];
  for (const region of resolution.regions) {
    const end = region.workStart + Math.max(region.workLines, 1);
    if (region.kind === "keep" || region.workStart >= selector.end || selector.start - 1 >= end) {
      continue;
    }
    if (region.kind === "unresolved" && (selector.start - 1 > region.workStart || selector.end < end)) {
      const fullSelection = `${resolution.path}:@${ownershipRegionRef(resolution, region)}`;
      throw new SodaError({
        code: "OWNERSHIP_UNRESOLVED",
        sdMessage: `soda: the range selects only part of an ambiguity component in ${resolution.path}.`,
        hint: `Select the complete component with '${fullSelection}' and explicit '-c <cl>' or '-d'.`,
        detail: { code: "OWNERSHIP_UNRESOLVED", path: resolution.path, sourceToken: resolution.sourceToken,
          regionId: region.id, claims: region.claims, fullSelection },
      });
    }
    selected.push(region);
  }
  return selected;
}

function ownershipHash(value: Buffer | string): string {
  return crypto.createHash("sha256").update(value).digest("hex");
}

export function seedWholeFileOwnership(read: OwnershipRead, cl: string): TextOwnershipCheckpoint {
  let baseStart = 0;
  let workStart = 0;
  const regions = alignLinesExact(read.base, read.work).map((segment, index): OwnershipRegion => {
    const id = ownershipHash(JSON.stringify([read.sourceToken, "seed", index]));
    const baseLines = segment.kind === "common" ? segment.lines.length : segment.headLines.length;
    const workLines = segment.kind === "common" ? segment.lines.length : segment.newLines.length;
    const span = { id, baseStart, baseLines, workStart, workLines };
    baseStart += baseLines;
    workStart += workLines;
    return segment.kind === "common" ? { ...span, kind: "keep" } : { ...span, kind: "edit", cl };
  });
  const checkpoint = createOwnershipCheckpoint({
    kind: "text", baseIdentity: read.baseIdentity, base: read.base.toString("base64"), work: read.work.toString("base64"), regions,
  });
  if (checkpoint.kind !== "text") {
    throw new SodaError({ code: "OWNERSHIP_INVARIANT", sdMessage: "Whole-file ownership did not produce a text checkpoint." });
  }
  return checkpoint;
}

export function resolveCheckpointOwnership(input: OwnershipInput): OwnershipResolution {
  const base = Buffer.from(input.base);
  const work = Buffer.from(input.work);
  const baseDigest = ownershipHash(base);
  if (baseDigest !== input.baseIdentity.digest) {
    throw new SodaError({
      code: "OWNERSHIP_CHANGED",
      sdMessage: `soda: base identity changed for ${input.path}.`,
      hint: "Read the current file ownership again before retrying.",
      detail: { code: "OWNERSHIP_CHANGED", path: input.path, baseIdentity: input.baseIdentity, observedBaseDigest: baseDigest },
    });
  }
  const basis = input.basis;
  const sourceToken = ownershipHash(JSON.stringify([
    "ownership-source-v3", input.depotPath, input.baseIdentity.commit, input.baseIdentity.blob, baseDigest,
    ownershipHash(work), input.pendingRevision, basis.kind === "whole-file" ? ["whole-file", basis.cl] : basis.revision,
  ]));
  const read: OwnershipRead = {
    path: input.path, depotPath: input.depotPath, sourceToken, baseIdentity: { ...input.baseIdentity }, base, work,
  };
  if (basis.kind === "whole-file") {
    const checkpoint = seedWholeFileOwnership(read, basis.cl);
    return { ...read, status: "resolved", regions: checkpoint.regions, nextCheckpoint: checkpoint };
  }
  if (basis.kind === "unresolved-file") {
    return { ...read, status: "unresolved", regions: null, previous: basis,
      diagnostics: [{ regionId: null, reason: "unresolved-file", claims: basis.claims, extent: null }] };
  }
  const transported = transportBaseOwnership(basis, read.baseIdentity, base);
  if (transported.status === "unresolved") {
    return { ...read, status: "unresolved", regions: null, previous: basis,
      diagnostics: transported.unresolved.map((region) => ({
        regionId: region.regionId, reason: region.reason, claims: region.claims, extent: null,
      })) };
  }
  const observed = resolveWorkOwnership(transported.checkpoint, work);
  if (observed.status === "resolved") {
    return { ...read, status: "resolved", regions: observed.regions, nextCheckpoint: observed.nextCheckpoint };
  }
  return { ...read, status: "unresolved", regions: observed.regions, previous: basis,
    diagnostics: observed.regions.flatMap((region): OwnershipDiagnostic[] => region.kind !== "unresolved" ? [] : [{
      regionId: region.id, reason: "work-ambiguous", claims: region.claims,
      extent: { baseStart: region.baseStart, baseLines: region.baseLines, workStart: region.workStart, workLines: region.workLines },
    }]) };
}

function unresolvedOwnership(resolution: OwnershipResolution, cl?: string): never {
  throw new SodaError({
    code: "OWNERSHIP_UNRESOLVED",
    sdMessage: `soda: cannot resolve ${cl === undefined ? "" : `${cl}'s `}ownership for ${resolution.path}.`,
    hint: `Keep a copy of the current file and inspect 'sd diff ${resolution.path}'. `
      + `Explicit whole-file 'sd assign' can repair ownership, but it takes all edits, including other changelists' edits.`,
    detail: {
      code: "OWNERSHIP_UNRESOLVED", path: resolution.path, depotPath: resolution.depotPath, cl,
      sourceToken: resolution.sourceToken, baseIdentity: resolution.baseIdentity,
      diagnostics: resolution.status === "unresolved" ? resolution.diagnostics : [],
    },
  });
}

export function projectCheckpointOwnership(resolution: OwnershipResolution, cl: string, mode: "include" | "exclude"): Buffer {
  if (resolution.regions === null || (resolution.status === "unresolved" && resolution.diagnostics.some((diagnostic) =>
    diagnostic.extent === null || diagnostic.claims.some((claim) => claim.cl === cl)))) {
    unresolvedOwnership(resolution, cl);
  }
  const base = splitLines(resolution.base);
  const work = splitLines(resolution.work);
  const regions = resolution.regions.map((region): Region => {
    const before = base.slice(region.baseStart, region.baseStart + region.baseLines);
    const after = work.slice(region.workStart, region.workStart + region.workLines);
    if (region.kind === "keep") {
      return { kind: "keep", lines: before };
    }
    if (region.kind === "unresolved") {
      return { kind: "keep", lines: mode === "include" ? before : after };
    }
    return { kind: "edit", cl: region.cl, headLines: before, newLines: after };
  });
  return mode === "include" ? materializeClBlob(regions, cl) : materializeExcludingClBlob(regions, cl);
}

export function checkpointChangelists(checkpoint: OwnershipCheckpoint): Set<string> {
  return new Set(checkpoint.kind === "unresolved-file" ? checkpoint.claims.map((claim) => claim.cl) :
    checkpoint.regions.flatMap((region) => region.kind === "edit" ? [region.cl] :
      region.kind === "unresolved" ? region.claims.map((claim) => claim.cl) : []));
}

type ChangeSegment = Extract<DiffSegment, { kind: "change" }>;

/**
 * Content signature of a change chunk: its HEAD pre-image bytes and worktree
 * post-image bytes. Stable across line-number shifts caused by edits elsewhere
 * in the file, so it can rebind a chunk whose position anchor went stale.
 */
export function chunkSignature(headLines: readonly Buffer[], newLines: readonly Buffer[]): string {
  const h = crypto.createHash("sha1");
  h.update(Buffer.concat(/* SAFETY: asserted as Buffer[]. */ headLines as Buffer[]));
  h.update(Buffer.from([0]));
  h.update(Buffer.concat(/* SAFETY: asserted as Buffer[]. */ newLines as Buffer[]));
  return h.digest("hex");
}

/**
 * Owner of each change segment, in order. Matching is assignment-centric so no
 * segment is claimed twice: exact position anchor first, then a unique content-
 * signature rebind for assignments whose anchor moved. Unclaimed segments get
 * `fallbackCl`.
 */
function resolveOwners(
  segments: readonly DiffSegment[],
  assignments: readonly ChunkAssignment[],
  fallbackCl: string,
): string[] {
  const changeSegs: ChangeSegment[] = segments.filter((s): s is ChangeSegment => s.kind === "change");
  const owner = new Array<string | undefined>(changeSegs.length);
  const used = new Set<number>();

  const unmatched: ChunkAssignment[] = [];
  for (const a of assignments) {
    const idx = changeSegs.findIndex(
      (s, i) =>
        !used.has(i) &&
        s.headStart === a.headStart &&
        s.headLines.length === a.headLines &&
        (!a.sig || chunkSignature(s.headLines, s.newLines) === a.sig),
    );
    if (idx >= 0) {
      used.add(idx);
      owner[idx] = a.cl;
    } else {
      unmatched.push(a);
    }
  }

  for (const a of unmatched) {
    if (!a.sig) {
      continue;
    }
    const candidates: number[] = [];
    for (let i = 0; i < changeSegs.length; i++) {
      if (used.has(i)) {
        continue;
      }
      if (chunkSignature(changeSegs[i].headLines, changeSegs[i].newLines) === a.sig) {
        candidates.push(i);
      }
    }
    if (candidates.length === 1) {
      used.add(candidates[0]);
      owner[candidates[0]] = a.cl;
    }
  }

  // Build with an explicit loop: `owner` is a sparse array and Array.map would
  // skip its holes, leaving never-assigned segments without the fallback owner.
  const result: string[] = [];
  for (let i = 0; i < changeSegs.length; i++) {
    result.push(owner[i] ?? fallbackCl);
  }
  return result;
}

/**
 * Align HEAD against the worktree and decide which changelist owns each change
 * segment. See {@link resolveOwners} for the matching rules.
 */
export function resolveRegions(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
  fallbackCl: string = DEFAULT_CL,
): Region[] {
  const segments = alignLines(headBytes, workBytes);
  const owners = resolveOwners(segments, assignments, fallbackCl);
  let ci = 0;
  return segments.map((s) => {
    if (s.kind === "common") {
      return { kind: "keep", lines: s.lines };
    }
    const cl = owners[ci];
    ci++;
    return { kind: "edit", cl, headLines: s.headLines, newLines: s.newLines };
  });
}

/** A contiguous run of worktree lines a changelist owns, 1-based inclusive. */
export interface OwnedRange {
  start: number;
  count: number;
}

/**
 * The worktree line ranges changelist `cl` owns in a file, for display. Used by
 * opened/status to show which chunks of a split file belong where.
 */
export function ownedChunkRanges(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
  cl: string,
  fallbackCl: string = DEFAULT_CL,
): OwnedRange[] {
  const segments = alignLines(headBytes, workBytes);
  const owners = resolveOwners(segments, assignments, fallbackCl);
  const changeSegs: ChangeSegment[] = segments.filter((s): s is ChangeSegment => s.kind === "change");
  const out: OwnedRange[] = [];
  for (let i = 0; i < changeSegs.length; i++) {
    if (owners[i] === cl && changeSegs[i].newLines.length > 0) {
      out.push({ start: changeSegs[i].workStart + 1, count: changeSegs[i].newLines.length });
    }
  }
  return out;
}

/** Render owned ranges compactly: single lines as "2", runs as "2-4". */
export function formatOwnedRanges(ranges: readonly OwnedRange[]): string {
  return ranges.map((r) => (r.count <= 1 ? `${r.start}` : `${r.start}-${r.start + r.count - 1}`)).join(",");
}

export interface ChunkView {
  /** Position of the chunk among the file's change chunks, in worktree order. */
  index: number;
  /** 1-based first worktree line of the chunk (the line for a pure deletion). */
  worktreeStart: number;
  /** Worktree line count; 0 for a pure deletion. */
  worktreeLines: number;
  /** 1-based first HEAD line the chunk replaces. */
  headStart: number;
  /** HEAD line count the chunk replaces; 0 for a pure insertion. */
  headLines: number;
  /** The changelist that currently owns the chunk (default when unassigned). */
  cl: string;
}

/**
 * The full per-chunk ownership model of a file: every change chunk with its
 * worktree range, HEAD anchor, and owning changelist. This is the structured
 * read that pairs with `sd chunk` writes; a visual layer renders these and
 * feeds `worktreeStart`..`worktreeStart+worktreeLines-1` straight back into
 * `sd chunk -c <cl> <file>:<a>-<b>`.
 */
export function chunkViews(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
  fallbackCl: string = DEFAULT_CL,
): ChunkView[] {
  const segments = alignLines(headBytes, workBytes);
  const owners = resolveOwners(segments, assignments, fallbackCl);
  const changeSegs: ChangeSegment[] = segments.filter((s): s is ChangeSegment => s.kind === "change");
  const out: ChunkView[] = [];
  for (let i = 0; i < changeSegs.length; i++) {
    const s = changeSegs[i];
    out.push({
      index: i,
      worktreeStart: s.workStart + 1,
      worktreeLines: s.newLines.length,
      headStart: s.headStart + 1,
      headLines: s.headLines.length,
      cl: owners[i],
    });
  }
  return out;
}

/** Assignments that match neither a position anchor nor a unique signature. */
export function unresolvedAssignments(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
): ChunkAssignment[] {
  const segments = alignLines(headBytes, workBytes);
  const changeSegs: ChangeSegment[] = segments.filter((s): s is ChangeSegment => s.kind === "change");
  const used = new Set<number>();
  const unresolved: ChunkAssignment[] = [];

  const remaining: ChunkAssignment[] = [];
  for (const a of assignments) {
    const idx = changeSegs.findIndex(
      (s, i) =>
        !used.has(i) &&
        s.headStart === a.headStart &&
        s.headLines.length === a.headLines &&
        (!a.sig || chunkSignature(s.headLines, s.newLines) === a.sig),
    );
    if (idx >= 0) {
      used.add(idx);
    } else {
      remaining.push(a);
    }
  }
  for (const a of remaining) {
    if (!a.sig) {
      unresolved.push(a);
      continue;
    }
    const candidates: number[] = [];
    for (let i = 0; i < changeSegs.length; i++) {
      if (!used.has(i) && chunkSignature(changeSegs[i].headLines, changeSegs[i].newLines) === a.sig) {
        candidates.push(i);
      }
    }
    if (candidates.length === 1) {
      used.add(candidates[0]);
    } else {
      unresolved.push(a);
    }
  }
  return unresolved;
}

/**
 * Remove changelist `cl`'s chunk assignments for a file, deleting the file's
 * ownership entry when nothing remains. Called whenever a file leaves a
 * changelist (submit, revert, change -d) so an assignment can never outlive the
 * changelist that owns it and silently mis-bind a future identical change.
 */
export function dropAssignments(ownership: ChunkOwnership | undefined, depotPath: string, cl: string): void {
  if (!ownership || !ownership[depotPath]) {
    return;
  }
  const remaining = ownership[depotPath].filter((a) => a.cl !== cl);
  if (remaining.length > 0) {
    ownership[depotPath] = remaining;
  } else {
    delete ownership[depotPath];
  }
}

/** Remove every chunk assignment naming changelist `cl`, across all files. */
export function dropAllAssignmentsForCl(ownership: ChunkOwnership | undefined, cl: string): void {
  if (!ownership) {
    return;
  }
  for (const depotPath of Object.keys(ownership)) {
    dropAssignments(ownership, depotPath, cl);
  }
}

/** Remove assignments naming any listed changelist with one ownership scan. */
export function dropAllAssignmentsForCls(ownership: ChunkOwnership | undefined, cls: ReadonlySet<string>): void {
  if (!ownership || cls.size === 0) {
    return;
  }
  for (const depotPath of Object.keys(ownership)) {
    const remaining = ownership[depotPath].filter((assignment) => !cls.has(assignment.cl));
    if (remaining.length > 0) {
      ownership[depotPath] = remaining;
    } else {
      delete ownership[depotPath];
    }
  }
}

/**
 * The bytes changelist `cl` contributes for a file, honoring chunk ownership.
 * Unassigned changes belong to `fallbackCl`: pass the submitting CL itself for a
 * whole-file changelist, or default for a chunk-split file whose remainder
 * stays in default.
 */
export function materializeWithOwnership(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
  cl: string,
  fallbackCl: string = DEFAULT_CL,
): Buffer {
  return materializeClBlob(resolveRegions(headBytes, workBytes, assignments, fallbackCl), cl);
}

/**
 * The worktree bytes with changelist `cl`'s chunks removed but every other
 * changelist's kept. This is what `revert -c <cl>` writes so reverting one
 * changelist never discards a sibling's chunks of the same file.
 */
export function materializeExcludingOwnership(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
  cl: string,
  fallbackCl: string = DEFAULT_CL,
): Buffer {
  return materializeExcludingClBlob(resolveRegions(headBytes, workBytes, assignments, fallbackCl), cl);
}

/** The current change segments of a file, for assignment and inspection. */
export function changeSegments(headBytes: Buffer, workBytes: Buffer): Array<Extract<DiffSegment, { kind: "change" }>> {
  return alignLines(headBytes, workBytes).filter((s): s is Extract<DiffSegment, { kind: "change" }> => s.kind === "change");
}

/** Assignments whose anchor no longer matches any current change segment. */
export function staleAssignments(
  headBytes: Buffer,
  workBytes: Buffer,
  assignments: readonly ChunkAssignment[],
): ChunkAssignment[] {
  const segs = changeSegments(headBytes, workBytes);
  return assignments.filter((a) => !segs.some((s) => s.headStart === a.headStart && s.headLines.length === a.headLines));
}
