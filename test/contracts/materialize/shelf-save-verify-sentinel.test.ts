import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";

import { collectUnrestoredPaths } from "../../../src/workspace/shelfSaveVerify.js";
import { RealSdRepo } from "../../support/realSdRepo.js";
import type { PendingState } from "../../../src/domain/types.js";

// sd apply stamps the head sentinel on every non add entry, so shelf save's restoration verifier must resolve it. A verifier that skips those entries silently reports a clean result it did not verify.

function pendingWith(repoRoot: string, haveRev: string): PendingState {
  const now = new Date().toISOString();
  return {
    version: 2,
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

describe("collectUnrestoredPaths handles head sentinel have-revisions", () => {
  it("reports an apply-origin path whose worktree bytes differ from HEAD", () => {
    const r = new RealSdRepo();
    try {
      r.git(["config", "core.autocrlf", "false"]);
      r.commit("a.txt", "head-content\n", "init");
      r.writeFile("a.txt", "NOT-restored\n");
      const got = collectUnrestoredPaths(pendingWith(r.cwd, "head"), "cl1", r.cwd);
      assert.deepEqual(got, ["a.txt"], "a sentinel have-revision whose worktree bytes differ from HEAD must be reported as unrestored, not silently skipped");
    } finally {
      r.destroy();
    }
  });

  it("reports nothing when the worktree already matches HEAD", () => {
    const r = new RealSdRepo();
    try {
      r.git(["config", "core.autocrlf", "false"]);
      r.commit("a.txt", "head-content\n", "init");
      const got = collectUnrestoredPaths(pendingWith(r.cwd, "head"), "cl1", r.cwd);
      assert.deepEqual(got, [], "a sentinel have-revision whose worktree already matches HEAD must not be reported");
    } finally {
      r.destroy();
    }
  });

  it("reports a path whose have-revision names an unreadable object", () => {
    const r = new RealSdRepo();
    try {
      r.git(["config", "core.autocrlf", "false"]);
      r.commit("a.txt", "head-content\n", "init");
      const missing = "0123456789abcdef0123456789abcdef01234567";
      const probe = r.git(["cat-file", "-e", missing]);
      assert.notEqual(probe.status, 0, "setup: the fabricated sha must not exist in the object store");
      const got = collectUnrestoredPaths(pendingWith(r.cwd, missing), "cl1", r.cwd);
      assert.deepEqual(got, ["a.txt"], "a have-revision whose committed content cannot be read must be reported as unrestored, because save cannot certify it restored a path it could not materialize");
    } finally {
      r.destroy();
    }
  });
});
