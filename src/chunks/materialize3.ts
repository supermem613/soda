import crypto from "node:crypto";
import { splitLines, joinLines } from "./lines.js";
import type { ChunkDecision } from "../domain/types.js";

export type { ChunkDecision } from "../domain/types.js";

/**
 * One side of a conflict chunk. A side is PRESENT with its lines (possibly
 * empty), or ABSENT when the file does not exist on that side: an add has no
 * base side, a delete has no ours/theirs side. Taking an absent side DELETES the
 * file (see `chunkProjection`). Absence is a whole-file property, so it appears
 * only on the single whole-file chunk a delete/modify derives to (`chunksOf`);
 * an interior conflict's sides are always present, because git always emits
 * content for each side of a hunk.
 */
export type ChunkSide =
  | { present: true; lines: Buffer[] }
  | { present: false };

/** A present side carrying `lines` (possibly empty). */
export function present(lines: Buffer[]): ChunkSide {
  return { present: true, lines };
}

/** The absent side: the file does not exist on this side. */
export const ABSENT: ChunkSide = { present: false };

/**
 * A chunk in worktree order: the core unit of a 3-way (base/ours/theirs) merge,
 * and the 3-way sibling of the 2-way changelist-ownership `Region` in
 * `materialize.ts`. The HEAD-vs-worktree axis has two states (`keep` / `edit`);
 * the merge axis has two states (`stable` / `conflict`). The two are NOT one
 * type: they model different operations (CL ownership vs merge divergence) and
 * share only this vocabulary and the content-addressed id scheme.
 *
 * `stable` is content all three sides agree on, OR a clean edit git auto-merged
 * outside any conflict (so the stable bytes are the MERGED result, not necessarily
 * equal to any one side). It is emitted once. `conflict` is a disputed span
 * carrying each side as a `ChunkSide`; per-side modes stay file-level on the
 * parent `CarryConflict`, never on the chunk, exactly as `Region` does not carry
 * per-region modes. Every line buffer keeps its own terminator so the render
 * below is byte-exact.
 *
 * Chunks are the per-conflict VIEW and the worktree renderer's input, not a
 * source for the whole-file sides: those are stored canonically on `CarryConflict`
 * (the A3-refined model). Do not reconstruct a whole side by concatenating one
 * `ref` across chunks; a clean auto-merged edit folds into `stable` and that
 * concatenation would mis-report the base/ours/theirs of the unconflicted span.
 */
export type Chunk =
  | { kind: "stable"; lines: Buffer[] }
  | { kind: "conflict"; id: string; base: ChunkSide; ours: ChunkSide; theirs: ChunkSide };

/** The fully decided projection of a conflicted file: its resolved content, or a
 *  deletion (a decided chunk took an absent side). */
export type FileProjection =
  | { kind: "content"; bytes: Buffer }
  | { kind: "deleted" };

/**
 * Stable, content-addressed identity of a conflict chunk: sha1 over the three
 * sides with a presence tag and a null separator, so add/add and edit/edit never
 * collide and an ABSENT side never hashes equal to an empty PRESENT side. Direct
 * analog of `chunkSignature` in `ownership.ts`. Because the sides are immutable
 * once recorded, the id is stable across reads and survives a parser/renderer
 * upgrade; a decision keyed by id stays bound iff the per-chunk triple is
 * byte-identical, which is exactly the rebase-carry invariant the merge model
 * relies on.
 */
export function chunkId(base: ChunkSide, ours: ChunkSide, theirs: ChunkSide): string {
  const h = crypto.createHash("sha1");
  for (const side of [base, ours, theirs]) {
    if (side.present) {
      h.update(Buffer.from([1]));
      h.update(joinLines(side.lines));
    } else {
      h.update(Buffer.from([0]));
    }
    h.update(Buffer.from([0]));
  }
  return h.digest("hex");
}

interface Fences {
  ours: string;
  base: string;
  sep: string;
  theirs: string;
}

function fencesFor(markerSize: number): Fences {
  return {
    ours: "<".repeat(markerSize),
    base: "|".repeat(markerSize),
    sep: "=".repeat(markerSize),
    theirs: ">".repeat(markerSize),
  };
}

/** True when `line` starts with a run of exactly `markerSize` of `ch`, i.e. it is
 *  a real fence rather than marker-like content (which is strictly shorter under
 *  dynamic marker sizing). */
function isFence(line: Buffer, ch: number, markerSize: number): boolean {
  if (line.length < markerSize) {
    return false;
  }
  for (let i = 0; i < markerSize; i++) {
    if (line[i] !== ch) {
      return false;
    }
  }
  // The fence char must not continue past markerSize (a longer run is content).
  return line[markerSize] !== ch;
}

const LT = 0x3c; // <
const PIPE = 0x7c; // |
const EQ = 0x3d; // =
const GT = 0x3e; // >

/**
 * Parse the output of `git merge-file -p --diff3` (see `threeWayMergeBlob` with
 * `{diff3:true}`) into ordered `Chunk[]`. Conflict boundaries are identical to the
 * 2-way output because the same merge runs under the hood, so the structured view
 * matches the worktree markers exactly. Label text after a fence is ignored; the
 * fence run length is fixed at `markerSize`. Every derived side is PRESENT: git
 * emits content for each side of a hunk, so absence is never produced here (only
 * `chunksOf` produces an absent side, for a whole-file delete/modify).
 */
export function parseDiff3Markers(bytes: Buffer, markerSize: number): Chunk[] {
  const lines = splitLines(bytes);
  const chunks: Chunk[] = [];
  let stable: Buffer[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!isFence(line, LT, markerSize)) {
      stable.push(line);
      i++;
      continue;
    }
    // Flush pending stable lines, then collect the conflict's three sides.
    if (stable.length > 0) {
      chunks.push({ kind: "stable", lines: stable });
      stable = [];
    }
    i++; // consume the `<<<<<<<` line
    const ours: Buffer[] = [];
    while (i < lines.length && !isFence(lines[i], PIPE, markerSize)) {
      ours.push(lines[i]);
      i++;
    }
    i++; // consume the `|||||||` line
    const base: Buffer[] = [];
    while (i < lines.length && !isFence(lines[i], EQ, markerSize)) {
      base.push(lines[i]);
      i++;
    }
    i++; // consume the `=======` line
    const theirs: Buffer[] = [];
    while (i < lines.length && !isFence(lines[i], GT, markerSize)) {
      theirs.push(lines[i]);
      i++;
    }
    i++; // consume the `>>>>>>>` line
    chunks.push({
      kind: "conflict",
      id: chunkId(present(base), present(ours), present(theirs)),
      base: present(base),
      ours: present(ours),
      theirs: present(theirs),
    });
  }
  if (stable.length > 0) {
    chunks.push({ kind: "stable", lines: stable });
  }
  return chunks;
}

function sideOf(chunk: Extract<Chunk, { kind: "conflict" }>, ref: "base" | "ours" | "theirs"): ChunkSide {
  return chunk[ref];
}

/** Ensure the accumulated bytes end on a line boundary before a synthesized fence
 *  line, so a side whose last line lacks a newline never glues onto a fence. */
function ensureLineStart(out: Buffer[]): void {
  if (out.length === 0) {
    return;
  }
  const last = out[out.length - 1];
  if (last.length > 0 && last[last.length - 1] !== 0x0a) {
    out.push(Buffer.from("\n"));
  }
}

function fenceLine(fence: string, label?: string): Buffer {
  return Buffer.from(label && label.length > 0 ? `${fence} ${label}\n` : `${fence}\n`);
}

/**
 * Render the worktree bytes for a conflicted file at any decision state. This is
 * the SINGLE renderer for the conflict view (the 3-way sibling of
 * `materializeClBlob`): a resolved chunk emits only its accepted side (an absent
 * accepted side contributes nothing); an unresolved chunk emits standard 2-way
 * `<<<<<<<` / `=======` / `>>>>>>>` markers grown to `markerSize` with each
 * present side's content between them; stable chunks pass through verbatim. The
 * worktree is therefore always a pure projection of `(chunks, decisions)`, never a
 * source of truth.
 *
 * This renders BYTES only. A decision that deletes the whole file (an accepted
 * absent side) is not expressible as bytes; `chunkProjection` is the authority for
 * the content-vs-deletion outcome.
 *
 * Optional `labels` name the two sides on the fences (defaults to bare fences).
 * The output is deterministic, so its hash is the crash-atomicity flush memo.
 */
export function markerBlob3(
  chunks: readonly Chunk[],
  decisions: ReadonlyMap<string, ChunkDecision>,
  markerSize: number,
  labels?: { ours?: string; theirs?: string },
): Buffer {
  const f = fencesFor(markerSize);
  const out: Buffer[] = [];
  for (const r of chunks) {
    if (r.kind === "stable") {
      out.push(...r.lines);
      continue;
    }
    const decision = decisions.get(r.id);
    if (decision) {
      const side = sideOf(r, decision.ref);
      if (side.present) {
        out.push(...side.lines);
      }
      continue;
    }
    ensureLineStart(out);
    out.push(fenceLine(f.ours, labels?.ours));
    if (r.ours.present) {
      out.push(...r.ours.lines);
    }
    ensureLineStart(out);
    out.push(fenceLine(f.sep));
    if (r.theirs.present) {
      out.push(...r.theirs.lines);
    }
    ensureLineStart(out);
    out.push(fenceLine(f.theirs, labels?.theirs));
  }
  return joinLines(out);
}

/**
 * The fully decided file outcome, or null when at least one conflict chunk is
 * still undecided. When every conflict is decided this collapses the chunks to a
 * single file projection: a deletion if any accepted side is ABSENT (a delete/
 * modify resolved toward the deleting side), otherwise the rendered content. This
 * is the SINGLE authority a resolver consults to decide between writing bytes and
 * removing the file, so `sd resolve --chunk` honors the same absent-side delete
 * semantics as the whole-file `sd resolve --accept` path.
 */
export function chunkProjection(
  chunks: readonly Chunk[],
  decisions: ReadonlyMap<string, ChunkDecision>,
  markerSize: number,
  labels?: { ours?: string; theirs?: string },
): FileProjection | null {
  for (const c of chunks) {
    if (c.kind === "conflict" && !decisions.has(c.id)) {
      return null;
    }
  }
  for (const c of chunks) {
    if (c.kind !== "conflict") {
      continue;
    }
    if (!sideOf(c, decisions.get(c.id)!.ref).present) {
      return { kind: "deleted" };
    }
  }
  return { kind: "content", bytes: markerBlob3(chunks, decisions, markerSize, labels) };
}
