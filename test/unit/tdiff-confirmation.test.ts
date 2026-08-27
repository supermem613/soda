import { test } from "node:test";
import assert from "node:assert/strict";
import { tdiffActionRequiresConfirmation } from "../../src/tdiff/actions.js";

test("tdiff confirms destructive and conflict-resolution actions", () => {
  assert.deepEqual(
    ["assign", "chunk", "revert", "revertCl", "submitCl", "resolveTakeRef", "resolveTakeChunk"]
      .map((command) => tdiffActionRequiresConfirmation(/* SAFETY: asserted as never. */ command as never)),
    [false, false, true, true, true, true, true],
  );
});
