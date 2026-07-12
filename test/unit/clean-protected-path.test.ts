import { describe, it } from "node:test";
import { strict as assert } from "node:assert";

import { isProtectedCleanPath } from "../../src/commands/clean.js";

// The carve-out is the whole safety story for a destructive verb: soda's own
// metadata (.sd) and the git store (.git) must never be a clean candidate,
// regardless of the -x flag. These are positive assertions that the protected
// classification IS present for every shape git status can hand us.
describe("isProtectedCleanPath", () => {
  it("protects .sd and everything under it", () => {
    assert.equal(isProtectedCleanPath(".sd"), true);
    assert.equal(isProtectedCleanPath(".sd/"), true);
    assert.equal(isProtectedCleanPath(".sd/config.json"), true);
    assert.equal(isProtectedCleanPath(".sd/worktrees/wt/pending.json"), true);
  });

  it("protects .git and everything under it", () => {
    assert.equal(isProtectedCleanPath(".git"), true);
    assert.equal(isProtectedCleanPath(".git/"), true);
    assert.equal(isProtectedCleanPath(".git/HEAD"), true);
  });

  it("normalizes backslash separators before classifying", () => {
    assert.equal(isProtectedCleanPath(".sd\\config.json"), true);
    assert.equal(isProtectedCleanPath(".git\\HEAD"), true);
  });

  it("does not protect ordinary worktree paths", () => {
    assert.equal(isProtectedCleanPath("src/app.ts"), false);
    assert.equal(isProtectedCleanPath("notes.txt"), false);
    assert.equal(isProtectedCleanPath("build/out.log"), false);
    // A path that merely contains .sd or .git as a substring, not as the first
    // segment, is a normal file and must be removable.
    assert.equal(isProtectedCleanPath("docs/.sderish.md"), false);
    assert.equal(isProtectedCleanPath("nested/.git-notes.txt"), false);
  });
});
