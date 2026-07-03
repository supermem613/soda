// Boundary tests for src/domain/depotPath.ts.
//
// These pin two known-bad behaviors so the fix can land green:
//   1. `repo` vs `repo2/file` — lowercase startsWith without separator check
//      lets a sibling with shared prefix slip into the depot path namespace.
//   2. `.git/anything` is currently NOT rejected by workspaceToDepot.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { workspaceToDepot } from "../../src/domain/depotPath.js";

describe("depotPath / boundary", () => {
  const repoRoot = process.platform === "win32" ? "C:\\workspace\\repo" : "/workspace/repo";
  const sibling = process.platform === "win32" ? "C:\\workspace\\repo2" : "/workspace/repo2";

  it("rejects a sibling directory whose path shares the repo prefix", () => {
    const victim = path.join(sibling, "victim.txt");
    assert.throws(
      () => workspaceToDepot(victim, repoRoot),
      /not under repo root|outside/i,
      `sibling-prefix slip: ${victim} was accepted; depot path would escape repo`,
    );
  });

  it("preserves platform case rules for legitimate in-repo paths", () => {
    const upper = process.platform === "win32" ? "C:\\WORKSPACE\\REPO\\src\\f.ts" : "/workspace/repo/src/f.ts";
    const root = process.platform === "win32" ? "c:\\workspace\\repo" : "/workspace/repo";
    const out = workspaceToDepot(upper, root);
    // Either: resolves cleanly (case-insensitive) or rejects with a clear
    // error. What MUST NOT happen: ../something escape.
    assert.doesNotMatch(out, /\.\.\//, `case mismatch produced escape: ${out}`);
  });

  it("rejects any .git/<x> path emanating from inside the repo", () => {
    const insideGit = path.join(repoRoot, ".git", "config");
    assert.throws(
      () => workspaceToDepot(insideGit, repoRoot),
      /\.git|not allowed|refuse/i,
      `.git/config accepted by workspaceToDepot; would let SD commands rewrite git internals`,
    );
  });
});
