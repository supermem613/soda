import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  applyFileMode,
  currentFileMode,
  hasConflictMarkers,
  healCarriedConflicts,
  recordChunkResolution,
  recordResolution
} from "./chunk-OJDWYB2N.js";
import {
  chunkProjection,
  chunksOf,
  markerBlob3
} from "./chunk-XDN6JO7E.js";
import {
  readConflicts,
  writeConflictsDirect
} from "./chunk-M3UCV6DB.js";
import {
  writeWorktreeFiltered
} from "./chunk-EV4QPXXP.js";
import {
  SodaError
} from "./chunk-4KH43DDD.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/merge/applyResolution.ts
import path from "node:path";
function sideForRef(rec, ref) {
  const resolvedRef = resolveRoleRef(rec, ref);
  const candidates = [];
  if (rec.currentRef) {
    candidates.push({ ref: rec.currentRef.ref, b64: rec.ours, mode: rec.oursMode ?? null });
  }
  if (rec.otherRef) {
    candidates.push({ ref: rec.otherRef.ref, b64: rec.theirs, mode: rec.theirsMode ?? null });
  }
  candidates.push({ ref: "base", b64: rec.base, mode: rec.baseMode ?? null });
  const hit = candidates.find((c) => c.ref === resolvedRef);
  if (!hit) {
    const valid = candidates.map((c) => c.ref).join(", ");
    throw new SodaError({
      sdMessage: `soda: '${ref}' is not a side of the conflict in ${rec.path}.`,
      hint: `Accept one of: ${valid}.`
    });
  }
  return { bytes: hit.b64 === null ? null : Buffer.from(hit.b64, "base64"), mode: hit.mode };
}
function resolveRoleRef(rec, ref) {
  if (ref === "current") {
    return rec.currentRef?.ref ?? ref;
  }
  if (ref === "incoming") {
    return rec.otherRef?.ref ?? ref;
  }
  return ref;
}
function applyResolution(ctx, input) {
  const repoRel = input.path;
  healCarriedConflicts(ctx);
  const { conflicts } = readConflicts(ctx.workspaceDir, ctx.wtName);
  const rec = conflicts.find((c) => c.path === repoRel);
  if (!rec) {
    throw new SodaError({
      sdMessage: `soda: no carried conflict at ${repoRel}.`,
      hint: "Run 'sd conflicts' to list carried conflicts."
    });
  }
  const abs = path.join(ctx.repoRoot, repoRel);
  if (input.kind === "take-chunk-ref") {
    return applyChunkResolution(ctx, rec, conflicts, input.chunkId, input.ref);
  }
  let resolved;
  if (input.kind === "take-ref") {
    const side = sideForRef(rec, input.ref);
    if (side.bytes === null) {
      if (fs.existsSync(abs)) {
        fs.rmSync(abs);
      }
    } else {
      writeWorktreeFiltered(ctx.repoRoot, repoRel, { bytes: side.bytes });
      applyFileMode(abs, side.mode);
    }
    resolved = { bytes: side.bytes, mode: side.mode, provenance: `take-ref:${input.ref}` };
  } else {
    const exists = fs.existsSync(abs);
    const content = exists ? fs.readFileSync(abs) : Buffer.alloc(0);
    if (hasConflictMarkers(content)) {
      throw new SodaError({
        sdMessage: `soda: ${repoRel} still contains conflict markers.`,
        hint: "Edit the file to remove the <<<<<<< / ======= / >>>>>>> markers, then run 'sd resolve' again."
      });
    }
    resolved = exists ? { bytes: content, mode: currentFileMode(abs), provenance: "take-worktree" } : { bytes: null, mode: null, provenance: "take-worktree" };
  }
  recordResolution(ctx.workspaceDir, rec.tripleHash, {
    resolution: resolved.bytes === null ? null : resolved.bytes.toString("base64"),
    mode: resolved.mode,
    provenance: resolved.provenance,
    recordedAt: (/* @__PURE__ */ new Date()).toISOString()
  });
  const remaining = conflicts.filter((c) => c.path !== repoRel);
  writeConflictsDirect(ctx.workspaceDir, ctx.wtName, {
    version: 2,
    conflicts: remaining
  });
  return { status: "resolved", remainingConflicts: remaining.length };
}
function identityToPositional(rec, ref) {
  const resolvedRef = resolveRoleRef(rec, ref);
  if (resolvedRef === rec.currentRef?.ref) {
    return "ours";
  }
  if (resolvedRef === rec.otherRef?.ref) {
    return "theirs";
  }
  if (resolvedRef === "base") {
    return "base";
  }
  const valid = [rec.currentRef?.ref, rec.otherRef?.ref, "base"].filter(Boolean).join(", ");
  throw new SodaError({
    sdMessage: `soda: '${ref}' is not a side of the conflict in ${rec.path}.`,
    hint: `Accept one of: ${valid}.`
  });
}
function applyChunkResolution(ctx, rec, conflicts, chunkId, ref) {
  const abs = path.join(ctx.repoRoot, rec.path);
  const { chunks, markerSize } = chunksOf(ctx.repoRoot, rec);
  const conflictChunks = chunks.filter((r) => r.kind === "conflict");
  if (!conflictChunks.some((r) => r.id === chunkId)) {
    const ids = conflictChunks.map((r) => r.id).join(", ");
    throw new SodaError({
      sdMessage: `soda: ${rec.path} has no conflict chunk '${chunkId}'.`,
      hint: `Run 'sd conflicts -c' to list chunk ids. Chunks: ${ids}.`
    });
  }
  const positional = identityToPositional(rec, ref);
  const decisionMap = new Map(Object.entries(rec.decisions ?? {}));
  decisionMap.set(chunkId, { kind: "take-ref", ref: positional });
  const newDecisions = Object.fromEntries(decisionMap);
  const labels = { ours: rec.currentRef?.ref, theirs: rec.otherRef?.ref };
  const mode = rec.oursMode ?? rec.theirsMode ?? null;
  const projection = chunkProjection(chunks, decisionMap, markerSize, labels);
  if (projection !== null) {
    if (projection.kind === "deleted") {
      if (fs.existsSync(abs)) {
        fs.rmSync(abs);
      }
      recordResolution(ctx.workspaceDir, rec.tripleHash, {
        resolution: null,
        mode: null,
        provenance: `take-chunk-refs:${Object.values(newDecisions).map((d) => d.ref).join(",")}`,
        recordedAt: (/* @__PURE__ */ new Date()).toISOString()
      });
    } else {
      writeWorktreeFiltered(ctx.repoRoot, rec.path, { bytes: projection.bytes });
      applyFileMode(abs, mode);
      recordResolution(ctx.workspaceDir, rec.tripleHash, {
        resolution: projection.bytes.toString("base64"),
        mode,
        provenance: `take-chunk-refs:${Object.values(newDecisions).map((d) => d.ref).join(",")}`,
        recordedAt: (/* @__PURE__ */ new Date()).toISOString()
      });
      for (const c of conflictChunks) {
        const d = newDecisions[c.id];
        if (d && c.base.present && c.ours.present && c.theirs.present) {
          recordChunkResolution(ctx.workspaceDir, c.id, d.ref, `take-chunk-ref:${ref}`);
        }
      }
    }
    const remaining = conflicts.filter((c) => c.path !== rec.path);
    writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 3, conflicts: remaining });
    return { status: "resolved", remainingConflicts: remaining.length };
  }
  const rendered = markerBlob3(chunks, decisionMap, markerSize, labels);
  const materialized = rendered.toString("base64");
  const updatedUnflushed = conflicts.map(
    (c) => c.path === rec.path ? { ...c, decisions: newDecisions, materialized, viewFlushed: false } : c
  );
  writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 3, conflicts: updatedUnflushed });
  fs.mkdirSync(path.dirname(abs), { recursive: true });
  fs.writeFileSync(abs, rendered);
  applyFileMode(abs, mode);
  const updatedFlushed = conflicts.map(
    (c) => c.path === rec.path ? { ...c, decisions: newDecisions, materialized, viewFlushed: true } : c
  );
  writeConflictsDirect(ctx.workspaceDir, ctx.wtName, { version: 3, conflicts: updatedFlushed });
  return { status: "resolved", remainingConflicts: conflicts.length };
}

export {
  applyResolution
};
