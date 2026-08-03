import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { diffFingerprints } from "../../scripts/contract-sensitivity.mjs";

describe("contract sensitivity fingerprints", () => {
  it("accepts an identical fingerprint", () => {
    assert.deepEqual(
      diffFingerprints(["alpha", "beta"], ["beta", "alpha"]),
      { added: [], removed: [] },
    );
  });

  it("rejects lost sensitivity", () => {
    assert.deepEqual(
      diffFingerprints(["alpha", "beta"], ["alpha"]),
      { added: [], removed: ["beta"] },
    );
  });

  it("rejects gained sensitivity", () => {
    assert.deepEqual(
      diffFingerprints(["alpha"], ["alpha", "beta"]),
      { added: ["beta"], removed: [] },
    );
  });
});
