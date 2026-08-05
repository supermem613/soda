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
