import { createHash } from "node:crypto";
import { minimumEditDistance } from "../diff/myers.js";
import { DEFAULT_CL } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { createOwnershipCheckpoint, type OwnershipBaseIdentity, type OwnershipClaim, type OwnershipRegion, type TextOwnershipCheckpoint } from "./checkpoint.js";
import { splitLines } from "./lines.js";

export const LINE_EDGE = { equal: 1, remove: 2, insert: 4, terminal: 8 } as const;

export interface CorrespondenceRow {
  start: number;
  steps: Uint8Array;
}

export interface LineCorrespondence {
  distance: number;
  rows: CorrespondenceRow[];
}

export interface EditIsland {
  beforeStart: number;
  beforeEnd: number;
  afterStart: number;
  afterEnd: number;
}

export type WorkOwnershipResolution =
  | { status: "resolved"; regions: OwnershipRegion[]; nextCheckpoint: TextOwnershipCheckpoint }
  | { status: "unresolved"; regions: OwnershipRegion[]; previous: TextOwnershipCheckpoint };

export interface BaseRegionPlacement {
  regionId: string;
  baseStart: number;
}

export interface UnresolvedBaseRegion {
  regionId: string;
  claims: OwnershipClaim[];
  reason: "base-overlap" | "base-ambiguous";
}

export type BaseOwnershipTransport =
  | { status: "transported"; checkpoint: TextOwnershipCheckpoint; placements: BaseRegionPlacement[] }
  | { status: "unresolved"; previous: TextOwnershipCheckpoint; unresolved: UnresolvedBaseRegion[]; placements: BaseRegionPlacement[] };

export function transportBaseOwnership(
  previous: TextOwnershipCheckpoint,
  identity: OwnershipBaseIdentity,
  base: Buffer,
): BaseOwnershipTransport {
  const oldBase = Buffer.from(previous.base, "base64");
  const patches = previous.regions.filter((region) => region.kind !== "keep");
  const placements: BaseRegionPlacement[] = [];
  const unresolved: UnresolvedBaseRegion[] = [];
  const currentLines = splitLines(base);
  if (oldBase.equals(base)) {
    for (const region of patches) {
      placements.push({ regionId: region.id, baseStart: region.baseStart });
    }
    if (previous.baseIdentity.commit === identity.commit && previous.baseIdentity.blob === identity.blob &&
      previous.baseIdentity.digest === identity.digest) {
      return { status: "transported", checkpoint: previous, placements };
    }
    const data: Omit<TextOwnershipCheckpoint, "revision"> = {
      kind: "text", baseIdentity: identity, base: previous.base, work: previous.work, regions: previous.regions,
    };
    if (previous.archive !== undefined) {
      data.archive = previous.archive;
    }
    const updated = createOwnershipCheckpoint(data);
    if (updated.kind !== "text") {
      invariant("Base transport did not produce a text checkpoint.");
    }
    return { status: "transported", checkpoint: updated, placements };
  }
  const graph = lineCorrespondence(oldBase, base);
  const islands = correspondenceIslands(graph);
  for (const region of patches) {
    const starts = new Set<number>();
    let overlap = false;
    if (region.baseLines === 0) {
      for (const start of anchorPlacements(graph, islands, region.baseStart, currentLines.length)) {
        starts.add(start);
      }
      overlap = islands.some((island) => island.beforeStart <= region.baseStart && island.beforeEnd >= region.baseStart &&
        island.afterStart < island.afterEnd &&
        ((island.beforeStart === region.baseStart && island.beforeEnd === region.baseStart) ||
          (island.beforeStart < region.baseStart && island.beforeEnd > region.baseStart)));
    } else {
      for (let i = region.baseStart; i < region.baseStart + region.baseLines; i += 1) {
        const row = graph.rows[i];
        for (let offset = 0; offset < row.steps.length; offset += 1) {
          const step = row.steps[offset];
          if ((step & LINE_EDGE.remove) || (i > region.baseStart && (step & LINE_EDGE.insert))) {
            overlap = true;
          }
          if (step & LINE_EDGE.equal) {
            starts.add(row.start + offset - (i - region.baseStart));
          }
        }
      }
    }
    if (overlap || starts.size !== 1) {
      unresolved.push({ regionId: region.id, claims: claimsOf(region), reason: overlap ? "base-overlap" : "base-ambiguous" });
    } else {
      const start = starts.values().next().value;
      if (start === undefined) {
        invariant("Base transport lost its unique pre-image placement.");
      }
      placements.push({ regionId: region.id, baseStart: start });
    }
  }
  if (unresolved.length > 0) {
    return { status: "unresolved", previous, unresolved, placements };
  }
  const mapped = new Map(placements.map((placement) => [placement.regionId, placement.baseStart]));
  const oldLines = splitLines(Buffer.from(previous.work, "base64"));
  const regions: OwnershipRegion[] = [];
  const workParts: Buffer[] = [];
  let baseCursor = 0;
  let workCursor = 0;
  const keepUntil = (end: number): void => {
    if (end < baseCursor) {
      invariant("Transported pre-images are not in monotone order.");
    }
    const length = end - baseCursor;
    if (length > 0) {
      appendRegion(regions, {
        id: createHash("sha256").update(JSON.stringify([previous.revision, identity, "base-keep", baseCursor, end])).digest("hex"),
        kind: "keep", baseStart: baseCursor, baseLines: length, workStart: workCursor, workLines: length,
      });
      workParts.push(Buffer.concat(currentLines.slice(baseCursor, end)));
      workCursor += length;
    }
    baseCursor = end;
  };
  for (const region of patches) {
    const start = mapped.get(region.id);
    if (start === undefined) {
      invariant("Base transport lost a proven pre-image.");
    }
    keepUntil(start);
    appendRegion(regions, { ...region, baseStart: start, workStart: workCursor });
    workParts.push(Buffer.concat(oldLines.slice(region.workStart, region.workStart + region.workLines)));
    baseCursor = start + region.baseLines;
    workCursor += region.workLines;
  }
  keepUntil(currentLines.length);
  try {
    const data: Omit<TextOwnershipCheckpoint, "revision"> = {
      kind: "text", baseIdentity: identity, base: base.toString("base64"), work: Buffer.concat(workParts).toString("base64"), regions,
    };
    if (previous.archive !== undefined) {
      data.archive = previous.archive;
    }
    const checkpoint = createOwnershipCheckpoint(data);
    if (checkpoint.kind !== "text") {
      invariant("Base transport did not produce a text checkpoint.");
    }
    return { status: "transported", checkpoint, placements };
  } catch (error) {
    if (error instanceof SodaError && error.code === "OWNERSHIP_STATE_INVALID") {
      invariant(`Base transport failed reconstruction: ${error.sdMessage}`);
    }
    throw error;
  }
}

type OwnershipAtom = OwnershipRegion & { order: number; anchors: Set<number>; fresh: boolean };

interface WorkBounds {
  start: number;
  end: number;
}

function anchorPlacements(graph: LineCorrespondence, islands: EditIsland[], gap: number, afterLines: number): Set<number> {
  const placements = new Set<number>();
  if (gap === 0) {
    placements.add(0);
  }
  if (gap === graph.rows.length - 1) {
    placements.add(afterLines);
  }
  for (const before of [gap - 1, gap]) {
    const row = graph.rows[before];
    if (!row) {
      continue;
    }
    for (let offset = 0; offset < row.steps.length; offset += 1) {
      if (row.steps[offset] & LINE_EDGE.equal) {
        placements.add(row.start + offset + (before === gap ? 0 : 1));
      }
    }
  }
  for (const island of islands) {
    if (gap >= island.beforeStart && gap <= island.beforeEnd) {
      if (gap < island.beforeEnd || island.beforeStart === island.beforeEnd) {
        placements.add(island.afterStart);
      }
      if (gap > island.beforeStart || island.beforeStart === island.beforeEnd) {
        placements.add(island.afterEnd);
      }
    }
  }
  return placements;
}

function invariant(message: string): never {
  throw new SodaError({
    code: "OWNERSHIP_INVARIANT",
    sdMessage: message,
    hint: "Keep pending state and work files unchanged. Run sd report create before retrying.",
    detail: { code: "OWNERSHIP_INVARIANT" },
  });
}

function claimsOf(region: OwnershipRegion): OwnershipClaim[] {
  return region.kind === "unresolved" ? region.claims : [{ id: region.id, cl: region.kind === "edit" ? region.cl : DEFAULT_CL }];
}

function appendRegion(regions: OwnershipRegion[], region: OwnershipRegion): void {
  if (region.baseLines === 0 && region.workLines === 0) {
    return;
  }
  const previous = regions.at(-1);
  if (previous && previous.baseStart + previous.baseLines === region.baseStart &&
    previous.workStart + previous.workLines === region.workStart &&
    ((previous.kind === "keep" && region.kind === "keep") ||
    (previous.kind === "edit" && region.kind === "edit" && previous.cl === region.cl &&
      (previous.workLines === 0) === (region.workLines === 0)))) {
    previous.baseLines += region.baseLines;
    previous.workLines += region.workLines;
  } else {
    regions.push(region);
  }
}

function restoredDeletionImage(
  component: OwnershipAtom[],
  base: Buffer,
  work: Buffer,
  baseStart: number,
  workStart: number,
  revision: string,
): OwnershipRegion[] | null {
  if (work.length === 0 || component.some((atom) => atom.workLines !== 0 || atom.kind !== "edit")) {
    return null;
  }
  const a = splitLines(base);
  const b = splitLines(work);
  const graph = lineCorrespondence(base, work);
  let matches = 0;
  for (const row of graph.rows) {
    for (const step of row.steps) {
      if (step & LINE_EDGE.equal) {
        matches += 1;
      }
    }
  }
  if (matches !== b.length || graph.distance !== a.length - b.length) {
    return null;
  }
  const source: OwnershipAtom[] = new Array(a.length);
  for (const atom of component) {
    for (let offset = 0; offset < atom.baseLines; offset += 1) {
      source[atom.baseStart - baseStart + offset] = atom;
    }
  }
  const regions: OwnershipRegion[] = [];
  const used = new Set<string>();
  let i = 0;
  let j = 0;
  while (i < a.length) {
    const row = graph.rows[i];
    const step = row.steps[j - row.start];
    const restored = Boolean(step & LINE_EDGE.equal);
    const atom = source[i];
    if (!atom || atom.kind !== "edit" || (!restored && !(step & LINE_EDGE.remove))) {
      invariant("Deletion restoration left its unique correspondence.");
    }
    const generated = createHash("sha256").update(JSON.stringify([revision, "restore", baseStart + i, workStart + j])).digest("hex");
    const span = { baseStart: baseStart + i, baseLines: 1, workStart: workStart + j };
    if (restored) {
      appendRegion(regions, { ...span, id: generated, kind: "keep", workLines: 1 });
      j += 1;
    } else {
      appendRegion(regions, { ...span, id: used.has(atom.id) ? generated : atom.id, kind: "edit", cl: atom.cl, workLines: 0 });
      used.add(atom.id);
    }
    i += 1;
  }
  return regions;
}

function normalizedComponent(
  base: Buffer,
  work: Buffer,
  baseStart: number,
  workStart: number,
  claims: OwnershipClaim[],
  unresolved: boolean,
  fresh: boolean,
  revision: string,
): OwnershipRegion[] {
  const a = splitLines(base);
  const b = splitLines(work);
  const idAt = (kind: string, i: number, j: number): string =>
    createHash("sha256").update(JSON.stringify([revision, kind, baseStart + i, workStart + j, claims])).digest("hex");
  const span = { id: idAt("component", 0, 0), baseStart, baseLines: a.length, workStart, workLines: b.length };
  if (base.equals(work)) {
    return [{ ...span, kind: "keep" }];
  }
  const owners = new Set(claims.map((claim) => claim.cl));
  if (unresolved || owners.size !== 1) {
    return [{ ...span, kind: "unresolved", claims }];
  }
  const cl = claims[0].cl;
  const graph = lineCorrespondence(base, work);
  let matches = 0;
  for (const row of graph.rows) {
    for (const step of row.steps) {
      if (step & LINE_EDGE.equal) {
        matches += 1;
      }
    }
  }
  const longest = (a.length + b.length - graph.distance) / 2;
  if (!fresh && matches !== longest) {
    return [{ ...span, kind: "unresolved", claims }];
  }
  const regions: OwnershipRegion[] = [];
  let i = 0;
  let j = 0;
  let oldStart = 0;
  let newStart = 0;
  let firstEdit = true;
  const flush = (): void => {
    if (i !== oldStart || j !== newStart) {
      appendRegion(regions, {
        id: firstEdit ? claims[0].id : idAt("edit", oldStart, newStart),
        kind: "edit", cl,
        baseStart: baseStart + oldStart, baseLines: i - oldStart,
        workStart: workStart + newStart, workLines: j - newStart,
      });
      firstEdit = false;
    }
  };
  while (i < a.length || j < b.length) {
    const row = graph.rows[i];
    const step = row.steps[j - row.start];
    if (step & LINE_EDGE.equal) {
      flush();
      appendRegion(regions, {
        id: idAt("keep", i, j), kind: "keep",
        baseStart: baseStart + i, baseLines: 1, workStart: workStart + j, workLines: 1,
      });
      i += 1;
      j += 1;
      oldStart = i;
      newStart = j;
    } else if (step & LINE_EDGE.remove) {
      i += 1;
    } else if (step & LINE_EDGE.insert) {
      j += 1;
    } else {
      invariant("Ownership normalization left the shortest-path graph.");
    }
  }
  flush();
  return regions;
}

export function resolveWorkOwnership(previous: TextOwnershipCheckpoint, work: Buffer): WorkOwnershipResolution {
  const oldWork = Buffer.from(previous.work, "base64");
  if (oldWork.equals(work)) {
    return previous.regions.some((region) => region.kind === "unresolved")
      ? { status: "unresolved", regions: previous.regions, previous }
      : { status: "resolved", regions: previous.regions, nextCheckpoint: previous };
  }
  const base = Buffer.from(previous.base, "base64");
  const baseLines = splitLines(base);
  const currentLines = splitLines(work);
  const graph = lineCorrespondence(oldWork, work);
  const atoms: OwnershipAtom[] = [];
  const parents: number[] = [];
  const oldAt: number[] = [];
  const labels = currentLines.map(() => new Set<number>());
  const add = (region: OwnershipRegion, order: number, fresh = false): number => {
    const index = atoms.length;
    atoms.push({ ...region, order, anchors: new Set(), fresh });
    parents.push(index);
    return index;
  };
  const inherited: OwnershipRegion[] = [];
  for (const region of previous.regions) {
    appendRegion(inherited, { ...region });
  }
  for (const region of inherited) {
    if (region.kind === "keep") {
      for (let offset = 0; offset < region.workLines; offset += 1) {
        const index = add({
          ...region, id: createHash("sha256").update(JSON.stringify([previous.revision, region.id, offset])).digest("hex"),
          baseStart: region.baseStart + offset, baseLines: 1,
          workStart: region.workStart + offset, workLines: 1,
        }, 2 * atoms.length + 1, true);
        oldAt[region.workStart + offset] = index;
      }
    } else {
      const index = add(region, 2 * atoms.length + 1);
      for (let i = region.workStart; i < region.workStart + region.workLines; i += 1) {
        oldAt[i] = index;
      }
    }
  }
  const originalCount = atoms.length;
  const root = (value: number): number => {
    let node = value;
    while (parents[node] !== node) {
      parents[node] = parents[parents[node]];
      node = parents[node];
    }
    return node;
  };
  const join = (left: number, right: number): boolean => {
    const a = root(left);
    const b = root(right);
    if (a === b) {
      return false;
    }
    parents[Math.max(a, b)] = Math.min(a, b);
    return true;
  };
  for (let i = 0; i < graph.rows.length; i += 1) {
    const row = graph.rows[i];
    for (let offset = 0; offset < row.steps.length; offset += 1) {
      if (row.steps[offset] & LINE_EDGE.equal) {
        labels[row.start + offset].add(oldAt[i]);
      }
    }
  }
  const islands = correspondenceIslands(graph);
  for (const island of islands) {
    const consumed = new Set<number>();
    for (let i = island.beforeStart; i < island.beforeEnd; i += 1) {
      consumed.add(oldAt[i]);
    }
    if (consumed.size === 0 && island.afterStart < island.afterEnd) {
      const inside = oldAt[island.beforeStart];
      if (inside !== undefined && atoms[inside].workStart < island.beforeStart) {
        consumed.add(inside);
      } else {
        const slot = atoms.findIndex((atom, index) => index < originalCount && atom.workStart >= island.beforeStart);
        const position = slot < 0 ? originalCount : slot;
        const anchor = slot < 0 ? baseLines.length : atoms[slot].baseStart;
        consumed.add(add({
          id: createHash("sha256").update(JSON.stringify([previous.revision, "new", island])).digest("hex"),
          kind: "edit", cl: DEFAULT_CL, baseStart: anchor, baseLines: 0,
          workStart: island.beforeStart, workLines: 0,
        }, 2 * position, true));
      }
    }
    const indices = [...consumed];
    for (const index of indices) {
      atoms[index].anchors.add(island.afterStart);
    }
    if (island.afterStart < island.afterEnd) {
      for (const index of indices) {
        join(indices[0], index);
      }
      for (let j = island.afterStart; j < island.afterEnd; j += 1) {
        labels[j].add(indices[0]);
      }
    }
  }
  const placedAnchors = new Map<number, Set<number>>();
  for (const atom of atoms) {
    if (atom.workLines === 0 && !atom.fresh) {
      const gap = atom.workStart;
      let placements = placedAnchors.get(gap);
      if (!placements) {
        placements = anchorPlacements(graph, islands, gap, currentLines.length);
        placedAnchors.set(gap, placements);
      }
      for (const placement of placements) {
        atom.anchors.add(placement);
      }
    }
  }
  for (const choices of labels) {
    const indices = [...choices];
    for (const index of indices) {
      join(indices[0], index);
    }
  }
  const ordered = atoms.map((_, index) => index).sort((a, b) => atoms[a].order - atoms[b].order || a - b);
  const groups = (): Map<number, number[]> => {
    const result = new Map<number, number[]>();
    for (const index of ordered) {
      const key = root(index);
      const members = result.get(key) ?? [];
      members.push(index);
      result.set(key, members);
    }
    return result;
  };
  const positions = new Array<number>(atoms.length);
  for (let position = 0; position < ordered.length; position += 1) {
    positions[ordered[position]] = position;
  }
  const workBounds = (): Map<number, WorkBounds> => {
    const result = new Map<number, WorkBounds>();
    for (let j = 0; j < labels.length; j += 1) {
      for (const index of labels[j]) {
        const key = root(index);
        const bounds = result.get(key);
        if (bounds) {
          bounds.end = j + 1;
        } else {
          result.set(key, { start: j, end: j + 1 });
        }
      }
    }
    return result;
  };
  const anchorBounds = (members: number[]): WorkBounds => {
    let start = Infinity;
    let end = -Infinity;
    for (const index of members) {
      for (const anchor of atoms[index].anchors) {
        start = Math.min(start, anchor);
        end = Math.max(end, anchor);
      }
    }
    return { start, end };
  };
  let changed: boolean;
  do {
    changed = false;
    const bounds = workBounds();
    for (const [key, members] of groups()) {
      const first = positions[members[0]];
      const last = positions[members[members.length - 1]];
      for (let position = first; position <= last; position += 1) {
        changed = join(members[0], ordered[position]) || changed;
      }
      const { start, end } = bounds.get(key) ?? anchorBounds(members);
      for (let j = start; j < end; j += 1) {
        for (const index of labels[j]) {
          changed = join(members[0], index) || changed;
        }
      }
    }
  } while (changed);
  const regions: OwnershipRegion[] = [];
  const bounds = workBounds();
  for (const [key, members] of groups()) {
    const component = members.map((index) => atoms[index]);
    let baseStart = Infinity;
    let baseEnd = 0;
    for (const atom of component) {
      baseStart = Math.min(baseStart, atom.baseStart);
      baseEnd = Math.max(baseEnd, atom.baseStart + atom.baseLines);
    }
    const at = bounds.get(key);
    const workStart = (at ?? anchorBounds(members)).start;
    const workEnd = at?.end ?? workStart;
    if (!Number.isFinite(workStart)) {
      invariant("Ownership transport could not place a surviving deletion anchor.");
    }
    const claims = [...new Map(component.flatMap(claimsOf).map((claim) => [claim.id, claim])).values()];
    const componentBase = Buffer.concat(baseLines.slice(baseStart, baseEnd));
    const componentWork = Buffer.concat(currentLines.slice(workStart, workEnd));
    const normalized = restoredDeletionImage(component, componentBase, componentWork, baseStart, workStart, previous.revision) ?? normalizedComponent(
      componentBase, componentWork, baseStart, workStart, claims,
      component.some((atom) => atom.kind === "unresolved" || (!atom.fresh && atom.workLines === 0 && atom.anchors.size > 1)),
      component.every((atom) => atom.fresh), previous.revision,
    );
    for (const region of normalized) {
      appendRegion(regions, region);
    }
  }
  let next: TextOwnershipCheckpoint;
  try {
    const data: Omit<TextOwnershipCheckpoint, "revision"> = {
      kind: "text", baseIdentity: previous.baseIdentity, base: previous.base, work: work.toString("base64"), regions,
    };
    if (previous.archive !== undefined) {
      data.archive = previous.archive;
    }
    const created = createOwnershipCheckpoint(data);
    if (created.kind !== "text") {
      invariant("Ownership transport did not produce a text checkpoint.");
    }
    next = created;
  } catch (error) {
    if (error instanceof SodaError && error.code === "OWNERSHIP_STATE_INVALID") {
      invariant(`Ownership transport failed reconstruction: ${error.sdMessage}`);
    }
    throw error;
  }
  return regions.some((region) => region.kind === "unresolved")
    ? { status: "unresolved", regions: next.regions, previous }
    : { status: "resolved", regions: next.regions, nextCheckpoint: next };
}

type IslandStart = Pick<EditIsland, "beforeStart" | "afterStart">;
type BoundaryStates = Array<Set<IslandStart> | undefined>;

export function correspondenceIslands(graph: LineCorrespondence): EditIsland[] {
  const islands: EditIsland[] = [];
  let states: BoundaryStates = new Array(graph.rows[0].steps.length);
  states[-graph.rows[0].start] = new Set([{ beforeStart: 0, afterStart: 0 }]);
  const merge = (target: BoundaryStates, index: number, sources: Set<IslandStart>): void => {
    const slot = target[index] ??= new Set();
    for (const source of sources) {
      slot.add(source);
    }
  };
  for (let i = 0; i < graph.rows.length; i += 1) {
    const row = graph.rows[i];
    const nextRow = graph.rows[i + 1];
    const next: BoundaryStates = new Array(nextRow?.steps.length ?? 0);
    for (let index = 0; index < row.steps.length; index += 1) {
      const sources = states[index];
      if (!sources) {
        continue;
      }
      const j = row.start + index;
      const step = row.steps[index];
      if (step & (LINE_EDGE.equal | LINE_EDGE.terminal)) {
        for (const source of sources) {
          if (source.beforeStart !== i || source.afterStart !== j) {
            islands.push({ ...source, beforeEnd: i, afterEnd: j });
          }
        }
      }
      if (step & LINE_EDGE.equal) {
        // One shared start per matching edge deduplicates boundary states, not complete scripts.
        const start = { beforeStart: i + 1, afterStart: j + 1 };
        (next[j + 1 - nextRow.start] ??= new Set()).add(start);
      }
      if (step & LINE_EDGE.remove) {
        merge(next, j - nextRow.start, sources);
      }
      if (step & LINE_EDGE.insert) {
        merge(states, index + 1, sources);
      }
    }
    states = next;
  }
  return islands;
}

interface CostRow {
  start: number;
  forward: Float64Array;
  backward: Float64Array;
}

export function lineCorrespondence(before: Buffer, after: Buffer): LineCorrespondence {
  const a = splitLines(before).map((line) => line.toString("latin1"));
  const b = splitLines(after).map((line) => line.toString("latin1"));
  const distance = minimumEditDistance(a, b);
  const delta = b.length - a.length;
  const lowDiagonal = Math.max(-distance, delta - distance);
  const highDiagonal = Math.min(distance, delta + distance);
  const costs: CostRow[] = Array.from({ length: a.length + 1 }, (_, i) => {
    const start = Math.max(0, i + lowDiagonal);
    const length = Math.min(b.length, i + highDiagonal) - start + 1;
    return {
      start,
      forward: new Float64Array(length).fill(Infinity),
      backward: new Float64Array(length).fill(Infinity),
    };
  });
  const costAt = (i: number, j: number, direction: "forward" | "backward"): number => {
    const row = costs[i];
    return row?.[direction][j - row.start] ?? Infinity;
  };
  for (let i = 0; i <= a.length; i += 1) {
    const row = costs[i];
    for (let index = 0; index < row.forward.length; index += 1) {
      const j = row.start + index;
      row.forward[index] = i === 0 && j === 0 ? 0 : Math.min(
        costAt(i - 1, j, "forward") + 1,
        costAt(i, j - 1, "forward") + 1,
        i > 0 && j > 0 && a[i - 1] === b[j - 1] ? costAt(i - 1, j - 1, "forward") : Infinity,
      );
    }
  }
  for (let i = a.length; i >= 0; i -= 1) {
    const row = costs[i];
    for (let index = row.backward.length - 1; index >= 0; index -= 1) {
      const j = row.start + index;
      row.backward[index] = i === a.length && j === b.length ? 0 : Math.min(
        costAt(i + 1, j, "backward") + 1,
        costAt(i, j + 1, "backward") + 1,
        i < a.length && j < b.length && a[i] === b[j] ? costAt(i + 1, j + 1, "backward") : Infinity,
      );
    }
  }
  const rows = costs.map((row, i): CorrespondenceRow => {
    const steps = new Uint8Array(row.forward.length);
    for (let index = 0; index < steps.length; index += 1) {
      const j = row.start + index;
      const forward = row.forward[index];
      if (forward + row.backward[index] !== distance) {
        continue;
      }
      if (i === a.length && j === b.length) {
        steps[index] = LINE_EDGE.terminal;
      }
      if (i < a.length && j < b.length && a[i] === b[j] && forward + costAt(i + 1, j + 1, "backward") === distance) {
        steps[index] |= LINE_EDGE.equal;
      }
      if (i < a.length && forward + 1 + costAt(i + 1, j, "backward") === distance) {
        steps[index] |= LINE_EDGE.remove;
      }
      if (j < b.length && forward + 1 + costAt(i, j + 1, "backward") === distance) {
        steps[index] |= LINE_EDGE.insert;
      }
    }
    return { start: row.start, steps };
  });
  return { distance, rows };
}
