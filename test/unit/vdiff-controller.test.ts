import { readFileSync } from "node:fs";
import { test } from "node:test";
import assert from "node:assert/strict";

test("vdiff routes live data refresh and actions through ReviewController", () => {
  const source = readFileSync("src/commands/vdiff.ts", "utf8");
  assert.match(source, /new ReviewController\(/);
  assert.match(source, /controller\.refresh\(\)/);
  assert.match(source, /controller\.dispatch\(action\)/);
  assert.match(source, /controllerQueue = result\.then/);
});
