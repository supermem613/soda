// Increment 7 — per-chunk rerere. A chunk resolution learned in one merge is
// stored content-addressed by the chunk's id (the sha1 over its three sides) under
// a `chunk:` cache namespace, distinct from the whole-file `file:` namespace. At
// the next merge, a conflict whose WHOLE-file triple differs (some other chunk
// changed) can still have an individual chunk auto-resolved when that chunk's
// triple recurs byte-identically. This file pins the cache primitives and the pure
// preResolveChunks classifier that recordMerge consumes.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  readResolutionCache,
  recordChunkResolution,
  lookupChunkInCache,
} from "../../src/workspace/resolutionCache.js";
import { resolutionCachePath } from "../../src/workspace/paths.js";
import { chunksOf } from "../../src/merge/conflictRegions.js";
import { preResolveChunks } from "../../src/merge/chunkRerere.js";
import type { ResolutionCache } from "../../src/domain/types.js";
import type { JsonObject } from "../../src/domain/json.js";

const repoRoot = process.cwd();

function tmpWorkspace(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "sd-chunk-rerere-")));
}

interface Sides {
  base: string | null;
  ours: string | null;
  theirs: string | null;
}

function sides(base: string, ours: string, theirs: string): Sides {
  return {
    base: Buffer.from(base).toString("base64"),
    ours: Buffer.from(ours).toString("base64"),
    theirs: Buffer.from(theirs).toString("base64"),
  };
}

/** The conflict chunk ids of a triple, in order. */
function chunkIds(s: Sides): string[] {
  return chunksOf(repoRoot, s).chunks.flatMap((c) => (c.kind === "conflict" ? [c.id] : []));
}

describe("chunk rerere cache (chunk: namespace)", () => {
  it("round-trips a chunk resolution keyed by chunk id under the chunk: namespace", () => {
    const dir = tmpWorkspace();
    try {
      recordChunkResolution(dir, "chunkid-1", "theirs", "take-chunk-ref:origin/main");
      const raw = /* SAFETY: asserted as { version: number; entries: JsonObject; }. */ JSON.parse(fs.readFileSync(resolutionCachePath(dir), "utf8")) as {
        version: number;
        entries: JsonObject;
      };
      assert.equal(raw.version, 2, "writing stays version 2");
      assert.ok(raw.entries["chunk:chunkid-1"], "stored under the chunk: namespace");
      assert.equal(raw.entries["chunkid-1"], undefined, "no bare key");
      assert.equal(raw.entries["file:chunkid-1"], undefined, "not under the file: namespace");

      const hit = lookupChunkInCache(readResolutionCache(dir), "chunkid-1");
      assert.ok(hit);
      assert.equal(hit!.ref, "theirs");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("misses an unknown chunk and never caches an empty id", () => {
    const dir = tmpWorkspace();
    try {
      recordChunkResolution(dir, "", "ours", "x");
      assert.deepEqual(readResolutionCache(dir).entries, {});
      assert.equal(lookupChunkInCache(readResolutionCache(dir), "nope"), null);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("a chunk key and a file key for the same hash do not collide", () => {
    const dir = tmpWorkspace();
    try {
      recordChunkResolution(dir, "samehash", "ours", "take-chunk-ref:feature-a");
      const cache = readResolutionCache(dir);
      assert.ok(lookupChunkInCache(cache, "samehash"), "chunk lookup finds the chunk entry");
      // The whole-file namespace is independent and empty for this hash.
      assert.equal(cache.entries["file:samehash"], undefined);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("preResolveChunks — classify a conflict against the chunk cache", () => {
  const BASE = "top\nA0\nmid\nB0\nbot\n";
  const OURS = "top\nA1\nmid\nB1\nbot\n";
  const THEIRS = "top\nA2\nmid\nB2\nbot\n";

  function emptyCache(): ResolutionCache {
    return { version: 2, entries: {} };
  }

  it("returns none when no chunk is cached", () => {
    const s = sides(BASE, OURS, THEIRS);
    const out = preResolveChunks(repoRoot, emptyCache(), s);
    assert.equal(out.kind, "none");
  });

  it("returns partial with a decision for a single cached chunk, others markered", () => {
    const s = sides(BASE, OURS, THEIRS);
    const [idA] = chunkIds(s);
    const cache = emptyCache();
    // Only the first chunk has a cached resolution (toward theirs).
    cache.entries["chunk:" + idA] = { ref: "theirs", provenance: "take-chunk-ref:origin/main", recordedAt: "t" };

    const out = preResolveChunks(repoRoot, cache, s, { ours: "feature-x", theirs: "origin/main" });
    assert.equal(out.kind, "partial");
    if (out.kind !== "partial") {
      return;
    }
    assert.equal(out.decisions[idA]?.ref, "theirs", "the cached chunk is pre-decided toward theirs");
    const rendered = out.markerBytes.toString("utf8");
    assert.match(rendered, /A2/, "the pre-resolved first chunk shows the accepted theirs side");
    assert.ok(!/A1\n=+/.test(rendered), "the first chunk is not markered");
    assert.ok(rendered.includes("<<<<<<<"), "the second, uncached chunk is still markered");
    assert.match(rendered, /B1\n=+\nB2/, "the second chunk still carries both sides");
  });

  it("returns full with the resolved bytes when every chunk is cached", () => {
    const s = sides(BASE, OURS, THEIRS);
    const [idA, idB] = chunkIds(s);
    const cache = emptyCache();
    cache.entries["chunk:" + idA] = { ref: "ours", provenance: "p", recordedAt: "t" };
    cache.entries["chunk:" + idB] = { ref: "theirs", provenance: "p", recordedAt: "t" };

    const out = preResolveChunks(repoRoot, cache, s);
    assert.equal(out.kind, "full");
    if (out.kind !== "full") {
      return;
    }
    assert.equal(out.bytes.toString("utf8"), "top\nA1\nmid\nB2\nbot\n", "full render takes A from ours and B from theirs");
  });

  it("returns none for a whole-file (absent-side) conflict so the file: cache handles it", () => {
    // A delete/modify: theirs absent. chunk-rerere must not touch it.
    const s: Sides = { base: Buffer.from("X\n").toString("base64"), ours: Buffer.from("X-mod\n").toString("base64"), theirs: null };
    const out = preResolveChunks(repoRoot, emptyCache(), s);
    assert.equal(out.kind, "none", "an absent-side conflict is left to the whole-file cache");
  });
});
