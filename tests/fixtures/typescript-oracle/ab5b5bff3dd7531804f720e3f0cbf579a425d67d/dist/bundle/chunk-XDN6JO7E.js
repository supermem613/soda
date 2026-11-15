import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  joinLines,
  markerSizeForBlobs,
  splitLines,
  threeWayMergeBlob
} from "./chunk-EV4QPXXP.js";

// src/chunks/materialize3.ts
import crypto from "node:crypto";
function present(lines) {
  return { present: true, lines };
}
var ABSENT = { present: false };
function chunkId(base, ours, theirs) {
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
function fencesFor(markerSize) {
  return {
    ours: "<".repeat(markerSize),
    base: "|".repeat(markerSize),
    sep: "=".repeat(markerSize),
    theirs: ">".repeat(markerSize)
  };
}
function isFence(line, ch, markerSize) {
  if (line.length < markerSize) {
    return false;
  }
  for (let i = 0; i < markerSize; i++) {
    if (line[i] !== ch) {
      return false;
    }
  }
  return line[markerSize] !== ch;
}
var LT = 60;
var PIPE = 124;
var EQ = 61;
var GT = 62;
function parseDiff3Markers(bytes, markerSize) {
  const lines = splitLines(bytes);
  const chunks = [];
  let stable = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!isFence(line, LT, markerSize)) {
      stable.push(line);
      i++;
      continue;
    }
    if (stable.length > 0) {
      chunks.push({ kind: "stable", lines: stable });
      stable = [];
    }
    i++;
    const ours = [];
    while (i < lines.length && !isFence(lines[i], PIPE, markerSize)) {
      ours.push(lines[i]);
      i++;
    }
    i++;
    const base = [];
    while (i < lines.length && !isFence(lines[i], EQ, markerSize)) {
      base.push(lines[i]);
      i++;
    }
    i++;
    const theirs = [];
    while (i < lines.length && !isFence(lines[i], GT, markerSize)) {
      theirs.push(lines[i]);
      i++;
    }
    i++;
    chunks.push({
      kind: "conflict",
      id: chunkId(present(base), present(ours), present(theirs)),
      base: present(base),
      ours: present(ours),
      theirs: present(theirs)
    });
  }
  if (stable.length > 0) {
    chunks.push({ kind: "stable", lines: stable });
  }
  return chunks;
}
function sideOf(chunk, ref) {
  return chunk[ref];
}
function ensureLineStart(out) {
  if (out.length === 0) {
    return;
  }
  const last = out[out.length - 1];
  if (last.length > 0 && last[last.length - 1] !== 10) {
    out.push(Buffer.from("\n"));
  }
}
function fenceLine(fence, label) {
  return Buffer.from(label && label.length > 0 ? `${fence} ${label}
` : `${fence}
`);
}
function markerBlob3(chunks, decisions, markerSize, labels) {
  const f = fencesFor(markerSize);
  const out = [];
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
function chunkProjection(chunks, decisions, markerSize, labels) {
  for (const c of chunks) {
    if (c.kind === "conflict" && !decisions.has(c.id)) {
      return null;
    }
  }
  for (const c of chunks) {
    if (c.kind !== "conflict") {
      continue;
    }
    if (!sideOf(c, decisions.get(c.id).ref).present) {
      return { kind: "deleted" };
    }
  }
  return { kind: "content", bytes: markerBlob3(chunks, decisions, markerSize, labels) };
}

// src/merge/conflictRegions.ts
function sideBuf(b64) {
  return b64 === null ? Buffer.alloc(0) : Buffer.from(b64, "base64");
}
function storedSide(b64) {
  return b64 === null ? ABSENT : present(splitLines(Buffer.from(b64, "base64")));
}
function wholeFileChunk(c) {
  const base = storedSide(c.base);
  const ours = storedSide(c.ours);
  const theirs = storedSide(c.theirs);
  const presentBlobs = [base, ours, theirs].flatMap((s) => s.present ? [Buffer.concat(s.lines)] : []);
  const chunk = { kind: "conflict", id: chunkId(base, ours, theirs), base, ours, theirs };
  return { chunks: [chunk], markerSize: markerSizeForBlobs(presentBlobs) };
}
function chunksOf(repoRoot, c) {
  if (c.ours === null || c.theirs === null) {
    return wholeFileChunk(c);
  }
  const r = threeWayMergeBlob(repoRoot, sideBuf(c.ours), sideBuf(c.base), sideBuf(c.theirs), { diff3: true });
  return { chunks: parseDiff3Markers(r.bytes, r.markerSize), markerSize: r.markerSize };
}

export {
  markerBlob3,
  chunkProjection,
  chunksOf
};
