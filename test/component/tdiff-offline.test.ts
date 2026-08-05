import { test } from "node:test";
import assert from "node:assert/strict";
import { renderCapturedTdiff } from "../../src/commands/tdiff.js";

test("tdiff renders captured sd diff JSON synchronously without HTTP or ANSI", () => {
  const text = renderCapturedTdiff(
    "test/fixtures/shared-core/diff-one.capture.json",
  );

  assert.match(text, /^sd tdiff/m);
  assert.match(text, /a\.txt/);
  assert.match(text, /-two/);
  assert.match(text, /\+TWO/);
  assert.equal(text.includes("http://"), false);
  assert.equal(text.includes("\u001b"), false);
  assert.equal(text.includes("assign"), false, "non-TTY output must expose no mutation controls");
  assert.ok(text.length < 2000, "non-TTY output must not contain screen-height padding");
});
