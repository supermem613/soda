import { strict as assert } from "node:assert";
import { test } from "node:test";

import { pal } from "../../src/git/pal.js";

test("PAL families are git repository operations", () => {
  assert.deepEqual(Object.keys(pal).sort(), [
    "blame",
    "bootstrap",
    "commit",
    "diff",
    "history",
    "index",
    "merge",
    "objects",
    "refs",
    "remote",
    "repo",
    "worktree",
  ]);
  assert.deepEqual(Object.keys(pal.bootstrap).sort(), ["clone", "connect", "init"]);
  assert.deepEqual(Object.keys(pal.repo).sort(), ["clone", "connect", "init"]);
});
