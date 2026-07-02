import assert from "node:assert/strict";
import { test } from "node:test";

import { TestRepo } from "../e2e/harness.js";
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

test("TestRepo direct file helpers mirror through a MemoryPal workspace", () => {
  const repo = new TestRepo();
  const backend = getGitBackend();
  assert.ok(backend instanceof MemGitBackend);

  const workspaceId = getWorkspaceId(repo);
  repo.writeFile("notes.txt", "hello");

  assert.equal(repo.readFile("notes.txt"), "hello");
  assert.equal(repo.exists("notes.txt"), true);
  assert.equal(backend.readFile(workspaceId, "notes.txt"), "hello");
  assert.equal(backend.exists(workspaceId, "notes.txt"), true);
});

test("TestRepo writeBytes/readBytes mirror bytes through a MemoryPal workspace", () => {
  const repo = new TestRepo();
  const backend = getGitBackend();
  assert.ok(backend instanceof MemGitBackend);

  const workspaceId = getWorkspaceId(repo);
  const bytes = Buffer.from("bin-data");

  repo.writeBytes("bin.dat", bytes);

  assert.deepEqual(repo.readBytes("bin.dat"), bytes);
  assert.equal(repo.exists("bin.dat"), true);
  assert.equal(backend.readFile(workspaceId, "bin.dat"), "bin-data");
});

test("independent TestRepo instances get distinct MemoryPal workspace ids", () => {
  const first = new TestRepo();
  const second = new TestRepo();
  const firstWorkspaceId = getWorkspaceId(first);
  const secondWorkspaceId = getWorkspaceId(second);

  assert.notEqual(firstWorkspaceId, secondWorkspaceId);

  first.writeFile("shared.txt", "alpha");

  assert.equal(first.exists("shared.txt"), true);
  assert.equal(second.exists("shared.txt"), false);
});
