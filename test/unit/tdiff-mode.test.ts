import { test } from "node:test";
import assert from "node:assert/strict";
import { determineTdiffMode } from "../../src/tdiff/mode.js";

test("tdiff uses interactive TUI only on a TTY and blocks non-TTY mutations", () => {
  assert.equal(determineTdiffMode({ inputIsTty: true, outputIsTty: true, mutating: false }), "interactive");
  assert.equal(determineTdiffMode({ inputIsTty: false, outputIsTty: false, mutating: false }), "read-only-text");
  assert.equal(determineTdiffMode({ inputIsTty: false, outputIsTty: false, mutating: true }), "reject-mutation");
});
