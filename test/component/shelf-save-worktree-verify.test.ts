import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { TestRepo } from "./harness.js";
import { collectUnrestoredPaths } from "../../src/workspace/shelfSaveVerify.js";
import type { PendingState } from "../../src/domain/types.js";

function pendingWith(repoRoot: string, haveRev: string): PendingState {
  const now = new Date().toISOString();
  return {
    version: 3,
    changelists: {
      cl1: {
        description: "t",
        files: [
          {
            workspacePath: path.join(repoRoot, "a.txt"),
            depotPath: "//depot/a.txt",
            action: "edit",
            type: "text",
            haveRev,
            openedAt: now,
          },
        ],
        createdAt: now,
        updatedAt: now,
      },
    },
  };
}

describe("shelf save worktree restoration verifier", () => {
  it("flags a path whose worktree still holds the pre-revert bytes and clears it once restored", async () => {
    const r = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
    try {
      const src = await r.newCl("src");
      const opened = await r.open("edit", ["a.txt"], { cl: src, content: "shelved\n" });
      assert.equal(opened.status, 0, opened.stderr);

      const snap = /* SAFETY: asserted as PendingState. */ r.readPending() as PendingState;
      assert.deepEqual(
        collectUnrestoredPaths(snap, src, r.cwd),
        ["a.txt"],
        "verifier must report a path whose worktree bytes differ from have-rev",
      );

      const reverted = await r.runSd(["revert", "-a", "-c", src]);
      assert.equal(reverted.status, 0, reverted.stderr);
      assert.equal(r.readFile("a.txt"), "base\n");
      assert.deepEqual(
        collectUnrestoredPaths(snap, src, r.cwd),
        [],
        "verifier must report a clean tree once every path sits at have-rev",
      );
    } finally {
      r.destroy();
    }
  });

  it("reports an apply-origin path whose worktree bytes differ from HEAD under head sentinel", () => {
    const r = new TestRepo({ seed: [["a.txt", "head-content\n", "init"]] });
    try {
      r.writeFile("a.txt", "NOT-restored\n");
      const got = collectUnrestoredPaths(pendingWith(r.cwd, "head"), "cl1", r.cwd);
      assert.deepEqual(
        got,
        ["a.txt"],
        "a sentinel have-revision whose worktree bytes differ from HEAD must be reported as unrestored",
      );
    } finally {
      r.destroy();
    }
  });

  it("reports nothing when the worktree already matches HEAD under head sentinel", () => {
    const r = new TestRepo({ seed: [["a.txt", "head-content\n", "init"]] });
    try {
      const got = collectUnrestoredPaths(pendingWith(r.cwd, "head"), "cl1", r.cwd);
      assert.deepEqual(got, [], "a sentinel have-revision whose worktree already matches HEAD must not be reported");
    } finally {
      r.destroy();
    }
  });

  it("reports a path whose have-revision names an unreadable object", () => {
    const r = new TestRepo({ seed: [["a.txt", "head-content\n", "init"]] });
    try {
      const missing = "0123456789abcdef0123456789abcdef01234567";
      const probe = r.runGit(["cat-file", "-e", missing]);
      assert.notEqual(probe.status, 0, "setup: the fabricated sha must not exist in the object store");
      const got = collectUnrestoredPaths(pendingWith(r.cwd, missing), "cl1", r.cwd);
      assert.deepEqual(
        got,
        ["a.txt"],
        "a have-revision whose committed content cannot be read must be reported as unrestored",
      );
    } finally {
      r.destroy();
    }
  });
});
