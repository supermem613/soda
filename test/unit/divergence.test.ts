import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { ReconcileError } from "../../src/git/divergence.js";

describe("ReconcileError", () => {
  it("carries conflict paths and merge tips for command-layer transaction recording", () => {
    const err = new ReconcileError(
      "conflict",
      "sd sync: aborting on 1 conflicting path(s).",
      ["log.jsonl"],
      {
        ours: "1111111111111111111111111111111111111111",
        theirs: "2222222222222222222222222222222222222222",
        base: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      },
    );

    assert.equal(err.code, "conflict");
    assert.deepEqual(err.paths, ["log.jsonl"]);
    assert.equal(err.ours, "1111111111111111111111111111111111111111");
    assert.equal(err.theirs, "2222222222222222222222222222222222222222");
    assert.equal(err.base, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
  });
});
