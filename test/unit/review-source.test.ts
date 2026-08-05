import { test } from "node:test";
import assert from "node:assert/strict";
import { assertReviewSourceSelector } from "../../src/review/source.js";

test("review sources reject every conflicting explicit selector combination", () => {
  for (const options of [
    { stdin: true, fromDiff: "diff.json" },
    { c: "HEAD", stdin: true },
    { c: "HEAD", fromDiff: "diff.json" },
    { stream: ".", stdin: true },
  ]) {
    assert.throws(
      () => assertReviewSourceSelector("tdiff", undefined, options),
      /source selector conflict/,
    );
  }
});
