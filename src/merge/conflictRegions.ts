import { threeWayMergeBlob, markerSizeForBlobs } from "./threeWayMerge.js";
import { splitLines } from "../chunks/lines.js";
import { parseDiff3Markers, chunkId, present, ABSENT, type Chunk, type ChunkSide } from "../chunks/materialize3.js";

/** The minimal stored sides `chunksOf` needs: each side as base64 bytes, or null
 *  when that side's file is absent. Both `CarryConflict` and `MergeConflictRecord`
 *  satisfy this, so chunk derivation is shared by the conflicts-read path and the
 *  merge-record path. */
export interface ConflictSides {
  base: string | null;
  ours: string | null;
  theirs: string | null;
}

function sideBuf(b64: string | null): Buffer {
  return b64 === null ? Buffer.alloc(0) : Buffer.from(b64, "base64");
}

/** A stored side as a `ChunkSide`: absent when the side's file does not exist
 *  (the stored blob is null), otherwise present with its lines. */
function storedSide(b64: string | null): ChunkSide {
  return b64 === null ? ABSENT : present(splitLines(Buffer.from(b64, "base64")));
}

/**
 * A whole-file add/delete/modify is a SINGLE chunk: one side's file does not
 * exist, so there is nothing to subdivide (you cannot derive interior regions of
 * a nonexistent file). The absent side is marked absent so taking it deletes the
 * file; the present side carries the whole file. This is the chunk representation
 * of the delete/modify the merge stored as a null `ours`/`theirs`, NOT a special
 * case bolted beside the chunk model.
 */
type WholeFileChunkResultContract = { chunks: Chunk[]; markerSize: number };
function wholeFileChunk(c: ConflictSides): WholeFileChunkResultContract {
  const base = storedSide(c.base);
  const ours = storedSide(c.ours);
  const theirs = storedSide(c.theirs);
  const presentBlobs = [base, ours, theirs].flatMap((s) => (s.present ? [Buffer.concat(s.lines)] : []));
  const chunk: Chunk = { kind: "conflict", id: chunkId(base, ours, theirs), base, ours, theirs };
  return { chunks: [chunk], markerSize: markerSizeForBlobs(presentBlobs) };
}

/**
 * Derive the structured chunks of a carried conflict ON DEMAND from its stored
 * sides. The chunks are never stored (the A3-refined model): the stored
 * `{base, ours, theirs}` blobs are the atomic inputs, and this re-derivation is
 * deterministic, so the chunk ids are stable across reads and soda versions.
 *
 * When a side's file is ABSENT (a delete/modify, stored as a null `ours`/`theirs`)
 * the file is one whole-file chunk with that side absent. Otherwise the chunks are
 * derived by re-running the same merge engine in diff3 mode and parsing its output;
 * the boundaries match the worktree markers exactly because both come from the same
 * `git merge-file` run.
 */
type ChunksOfResultContract = { chunks: Chunk[]; markerSize: number };
export function chunksOf(repoRoot: string, c: ConflictSides): ChunksOfResultContract {
  if (c.ours === null || c.theirs === null) {
    return wholeFileChunk(c);
  }
  const r = threeWayMergeBlob(repoRoot, sideBuf(c.ours), sideBuf(c.base), sideBuf(c.theirs), { diff3: true });
  return { chunks: parseDiff3Markers(r.bytes, r.markerSize), markerSize: r.markerSize };
}
