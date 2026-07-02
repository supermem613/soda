import assert from "node:assert/strict";
import { test } from "node:test";

import { TestRepo, TestRepoSnapshot } from "../e2e/harness.js";
import { MemGitBackend } from "../../src/platform/memgit/backend.js";
import { getGitBackend } from "../../src/platform/proc.js";

type MemoryWorkspaceRepo = TestRepo & {
  memoryWorkspaceId?: string;
  getMemoryWorkspaceId?: () => string;
};

function getWorkspaceId(repo: TestRepo): string {
  const accessor = repo as MemoryWorkspaceRepo;
  const workspaceId = accessor.memoryWorkspaceId ?? accessor.getMemoryWorkspaceId?.();
  assert.equal(typeof workspaceId, "string");
  return workspaceId;
}

test("TestRepoSnapshot.capture(source).create() clones committed files, helper bytes, and git HEAD", () => {
  const source = new TestRepo();
  const backend = getGitBackend();
  assert.ok(backend instanceof MemGitBackend);

  try {
    source.externalCommit("tracked.txt", "tracked", "initial commit");
    source.writeFile("helper.txt", "helper-bytes");

    const snapshot = TestRepoSnapshot.capture(source);
    const child = snapshot.create();
    try {
      assert.equal(child.readFile("tracked.txt"), "tracked");
      assert.equal(child.exists("tracked.txt"), true);

      const sourceHead = source.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.equal(child.runGit(["rev-parse", "HEAD"]).stdout.trim(), sourceHead);

      const workspaceId = getWorkspaceId(child);
      assert.equal(backend.readFile(workspaceId, "helper.txt"), "helper-bytes");
      assert.equal(backend.exists(workspaceId, "helper.txt"), true);
      assert.notEqual(child.cwd, source.cwd);
      assert.notEqual(child.home, source.home);
    } finally {
      child.destroy();
    }
  } finally {
    source.destroy();
  }
});

test("TestRepoSnapshot children isolate filesystem, workspace bytes, and git commits", () => {
  const source = new TestRepo();
  const backend = getGitBackend();
  assert.ok(backend instanceof MemGitBackend);

  try {
    source.externalCommit("base.txt", "base", "base commit");
    const sourceHead = source.runGit(["rev-parse", "HEAD"]).stdout.trim();

    const snapshot = TestRepoSnapshot.capture(source);
    const firstChild = snapshot.create();
    const secondChild = snapshot.create();
    try {
      firstChild.writeFile("first.txt", "from-first");
      firstChild.externalCommit("first-committed.txt", "first", "first child");

      secondChild.writeFile("second.txt", "from-second");
      secondChild.externalCommit("second-committed.txt", "second", "second child");

      const firstWorkspaceId = getWorkspaceId(firstChild);
      const secondWorkspaceId = getWorkspaceId(secondChild);
      assert.notEqual(firstWorkspaceId, secondWorkspaceId);

      assert.equal(firstChild.readFile("first.txt"), "from-first");
      assert.equal(secondChild.readFile("second.txt"), "from-second");
      assert.equal(source.exists("first.txt"), false);
      assert.equal(source.exists("second.txt"), false);
      assert.equal(firstChild.exists("second.txt"), false);
      assert.equal(secondChild.exists("first.txt"), false);

      assert.equal(backend.readFile(firstWorkspaceId, "first.txt"), "from-first");
      assert.equal(backend.exists(firstWorkspaceId, "second.txt"), false);
      assert.equal(backend.readFile(secondWorkspaceId, "second.txt"), "from-second");
      assert.equal(backend.exists(secondWorkspaceId, "first.txt"), false);

      const firstHead = firstChild.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const secondHead = secondChild.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.notEqual(firstHead, sourceHead);
      assert.notEqual(secondHead, sourceHead);
      assert.notEqual(firstHead, secondHead);
      assert.equal(firstChild.readFile("first-committed.txt"), "first");
      assert.equal(secondChild.readFile("second-committed.txt"), "second");
      assert.equal(source.exists("first-committed.txt"), false);
      assert.equal(source.exists("second-committed.txt"), false);
    } finally {
      secondChild.destroy();
      firstChild.destroy();
    }
  } finally {
    source.destroy();
  }
});

// Benchmark plan: compare snapshot child creation against rebuilding a carried-conflict
// fixture once the implementation exists; keep it deterministic and avoid timing assertions.
