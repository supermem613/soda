import { test } from "node:test";
import assert from "node:assert/strict";
import { TDIFF_CAPABILITIES } from "../../src/tdiff/capabilities.js";

test("tdiff publishes explicit parity tiers", () => {
  assert.deepEqual(TDIFF_CAPABILITIES.map((item) => item.tier), [
    "parity-now",
    "parity-now",
    "parity-now",
    "acceptable-degradation",
    "browser-only",
  ]);
});
