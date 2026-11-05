import { test } from "node:test";
import assert from "node:assert/strict";
import { buildTdiffAction } from "../../src/tdiff/actions.js";

const selected = { kind: "file", path: "a.txt", cl: "default" };

test("tdiff maps all seven mutation commands to the shared review action contract", () => {
  assert.deepEqual(buildTdiffAction("assign", selected, { cl: "next" }), {
    action: "assign", files: ["a.txt"], cl: "next",
  });
  assert.deepEqual(buildTdiffAction("chunk", selected, { cl: "next", line: "12" }), {
    action: "chunk", file: "a.txt", cl: "next", line: 12,
  });
  assert.deepEqual(buildTdiffAction("chunk", selected, {
    cl: "next",
    regionRef: "observed-region-ref",
    sourceToken: "observed-source-token",
  }), {
    action: "chunk",
    file: "a.txt",
    cl: "next",
    regionRef: "observed-region-ref",
    sourceToken: "observed-source-token",
  });
  assert.deepEqual(buildTdiffAction("chunk", {
    kind: "chunk",
    path: "a.txt",
    regionRef: "current-region-ref",
    sourceToken: "current-source-token",
  }, {
    cl: "next",
    line: "12",
    regionRef: "stale-region-ref",
    sourceToken: "stale-source-token",
  }), {
    action: "chunk",
    file: "a.txt",
    cl: "next",
    regionRef: "stale-region-ref",
    sourceToken: "stale-source-token",
  });
  assert.deepEqual(buildTdiffAction("revert", selected, {}), {
    action: "revert", files: ["a.txt"],
  });
  assert.deepEqual(buildTdiffAction("revertCl", selected, {}), {
    action: "revertCl", cl: "default",
  });
  assert.deepEqual(buildTdiffAction("submitCl", selected, {}), {
    action: "submitCl", cl: "default",
  });
  assert.deepEqual(buildTdiffAction("resolveTakeRef", selected, { ref: "other" }), {
    action: "resolveTakeRef", path: "a.txt", ref: "other",
  });
  assert.deepEqual(buildTdiffAction("resolveTakeChunk", selected, { chunk: "chunk-1", ref: "other" }), {
    action: "resolveTakeChunk", path: "a.txt", chunk: "chunk-1", ref: "other",
  });
  assert.deepEqual(
    buildTdiffAction("resolveTakeChunk", { kind: "mergeChunk", path: "a.txt" }, { chunk: "chunk-1", ref: "other" }),
    { action: "resolveTakeChunk", path: "a.txt", chunk: "chunk-1", ref: "other" },
  );
});

test("tdiff refuses every mutation for a read-only selected record", () => {
  const readOnly = { ...selected, readOnly: true };
  assert.throws(() => buildTdiffAction("assign", readOnly, { cl: "next" }), /read.only/i);
  assert.throws(() => buildTdiffAction("chunk", readOnly, { cl: "next", line: "1" }), /read.only/i);
  assert.throws(() => buildTdiffAction("revert", readOnly, {}), /read.only/i);
  assert.throws(() => buildTdiffAction("revertCl", readOnly, {}), /read.only/i);
  assert.throws(() => buildTdiffAction("submitCl", readOnly, {}), /read.only/i);
  assert.throws(() => buildTdiffAction("resolveTakeRef", readOnly, { ref: "other" }), /read.only/i);
  assert.throws(() => buildTdiffAction("resolveTakeChunk", readOnly, { chunk: "chunk-1", ref: "other" }), /read.only/i);
});

test("tdiff never completes a partial stale region identity from the selected record", () => {
  assert.throws(
    () => buildTdiffAction("chunk", { ...selected, sourceToken: "current-token" }, {
      cl: "next",
      line: "12",
      regionRef: "provided-stale-ref",
    }),
    /source token is required/i,
  );
});
