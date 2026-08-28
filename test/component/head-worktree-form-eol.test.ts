import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { fs } from "../../src/platform/hostFs.js";
import { worktreeName } from "../../src/git/head.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { readPending } from "../../src/workspace/pending.js";
import { TestRepo } from "../support/testRepo.js";

interface ChunkRecord {
  kind?: string;
  path?: string;
  worktreeStart?: number;
  worktreeLines?: number;
}

function assertGitOk(result: { status: number; stdout: string; stderr: string }, context: string): void {
  assert.equal(result.status, 0, `${context}\n${result.stderr || result.stdout}`);
}

function writeFixture(repo: TestRepo, relpath: string, content: string): void {
  fs.writeFileSync(path.join(repo.cwd, relpath), content, "utf8");
}

function readFixture(repo: TestRepo, relpath: string): string {
  return fs.readFileSync(path.join(repo.cwd, relpath), "utf8");
}

function commitFixture(repo: TestRepo, relpath: string, content: string, message: string): void {
  writeFixture(repo, relpath, content);
  assertGitOk(repo.runGit(["add", relpath]), `git add ${relpath}`);
  assertGitOk(repo.runGit(["commit", "-qm", message]), `git commit ${message}`);
}

function parsedData<T>(result: { stdout: string }): T[] {
  return (/* SAFETY: asserted as { data: T[] }. */ JSON.parse(result.stdout) as { data: T[] }).data;
}

// `sd diff` emits a heterogeneous stream whose records are tagged meta, file and
// chunk, so chunk records must be selected by that tag. `sd chunks` emits only
// chunk records and carries no tag. Selecting them with one predicate would
// require the two commands to share an output schema, which they do not.
function diffChunks(result: { stdout: string }): ChunkRecord[] {
  return parsedData<ChunkRecord>(result).filter((record) => record.kind === "chunk" && record.path === "f.txt");
}

function listedChunks(result: { stdout: string }): ChunkRecord[] {
  return parsedData<ChunkRecord>(result).filter((record) => record.path === "f.txt");
}

function chunkRecord(records: ChunkRecord[]): Array<{ path?: string; worktreeStart?: number; worktreeLines?: number }> {
  return records.map((record) => ({
    path: record.path,
    worktreeStart: record.worktreeStart,
    worktreeLines: record.worktreeLines,
  }));
}

describe("head worktree form under autocrlf", () => {
  it("reports one chunk for a one-line edit whose checkout form differs from the committed blob", async () => {
    const r = new TestRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      assertGitOk(r.runGit(["config", "user.email", "test@example.com"]), "set git user.email");
      assertGitOk(r.runGit(["config", "user.name", "Test User"]), "set git user.name");

      commitFixture(r, "f.txt", "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n", "seed");
      assert.equal(readFixture(r, "f.txt"), "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n", "seed content should be committed");

      writeFixture(r, "f.txt", "1\r\nB\r\n3\r\n4\r\n5\r\n6\r\n7\r\n");

      const change = await r.runSd(["change", "wip"]);
      assert.equal(change.status, 0, `setup: sd change wip: ${change.stderr || change.stdout}`);
      const assign = await r.runSd(["assign", "-c", "wip", "f.txt"]);
      assert.equal(assign.status, 0, `setup: sd assign f.txt: ${assign.stderr || assign.stdout}`);

      const diff = await r.runSd(["diff"]);
      assert.equal(diff.status, 0, `setup: sd diff: ${diff.stderr || diff.stdout}`);
      const chunks = await r.runSd(["chunks", "f.txt"]);
      assert.equal(chunks.status, 0, `setup: sd chunks f.txt: ${chunks.stderr || chunks.stdout}`);

      assert.deepEqual(
        chunkRecord(diffChunks(diff)),
        [{ path: "f.txt", worktreeStart: 2, worktreeLines: 1 }],
        "sd diff must report exactly one chunk anchored at worktree line 2 for a one-line edit under autocrlf",
      );
      assert.deepEqual(
        chunkRecord(listedChunks(chunks)),
        [{ path: "f.txt", worktreeStart: 2, worktreeLines: 1 }],
        "sd chunks must anchor the chunk at worktree line 2 under autocrlf",
      );
    } finally {
      r.destroy();
    }
  });

  it("prunes a pending entry from a sibling changelist once submit fully consumes it", async () => {
    const r = new TestRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      assertGitOk(r.runGit(["config", "user.email", "test@example.com"]), "set git user.email");
      assertGitOk(r.runGit(["config", "user.name", "Test User"]), "set git user.name");

      commitFixture(r, "f.txt", "a\r\nb\r\nc\r\n", "seed");
      assert.equal(readFixture(r, "f.txt"), "a\r\nb\r\nc\r\n", "seed content should be committed");

      writeFixture(r, "f.txt", "A\r\nB\r\nC\r\n");

      const change = await r.runSd(["change", "cl-a"]);
      assert.equal(change.status, 0, `setup: sd change cl-a: ${change.stderr || change.stdout}`);
      const chunk = await r.runSd(["chunk", "-c", "cl-a", "f.txt:1-3"]);
      assert.equal(chunk.status, 0, `setup: sd chunk -c cl-a f.txt:1-3: ${chunk.stderr || chunk.stdout}`);

      const submit = await r.runSd(["submit", "-c", "cl-a"]);
      assert.equal(submit.status, 0, `setup: sd submit -c cl-a: ${submit.stderr || submit.stdout}`);

      const pending = readPending(repoWorkspaceDir(r.cwd), worktreeName(r.cwd));
      const stillOpened = Object.values(pending.changelists)
        .flatMap((changelist) => changelist.files)
        .find((file) => file.depotPath.endsWith("f.txt"));

      assert.equal(
        stillOpened,
        undefined,
        "sd submit must prune a pending entry it fully consumed; f.txt is still opened after the submit",
      );
    } finally {
      r.destroy();
    }
  });

  it("reverts only the named changelist's chunk and leaves the worktree in checkout form", async () => {
    const r = new TestRepo({ gitConfig: { "core.autocrlf": "true" } });
    try {
      assertGitOk(r.runGit(["config", "user.email", "test@example.com"]), "set git user.email");
      assertGitOk(r.runGit(["config", "user.name", "Test User"]), "set git user.name");

      commitFixture(r, "f.txt", "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n", "seed");
      assert.equal(readFixture(r, "f.txt"), "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n", "seed content should be committed");

      writeFixture(r, "f.txt", "1\r\nB\r\n3\r\n4\r\n5\r\nF\r\n7\r\n");

      const change = await r.runSd(["change", "cl-a"]);
      assert.equal(change.status, 0, `setup: sd change cl-a: ${change.stderr || change.stdout}`);
      const chunk = await r.runSd(["chunk", "-c", "cl-a", "f.txt:2-2"]);
      assert.equal(chunk.status, 0, `setup: sd chunk -c cl-a f.txt:2-2: ${chunk.stderr || chunk.stdout}`);

      const revert = await r.runSd(["revert", "-c", "cl-a", "f.txt"]);
      assert.equal(revert.status, 0, `setup: sd revert -c cl-a f.txt: ${revert.stderr || revert.stdout}`);

      assert.equal(
        readFixture(r, "f.txt"),
        "1\r\n2\r\n3\r\n4\r\n5\r\nF\r\n7\r\n",
        "sd revert -c must restore only cl-a's chunk and keep the worktree in CRLF checkout form",
      );
    } finally {
      r.destroy();
    }
  });
});
