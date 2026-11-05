import { strict as assert } from "node:assert";
import { createHash, randomUUID } from "node:crypto";
import { describe, it } from "node:test";
import { fs } from "../../src/platform/hostFs.js";
import { readHeadDirect, worktreeName } from "../../src/git/head.js";
import { ownershipPendingRevision, stageOwnershipOperation } from "../../src/chunks/operation.js";
import { mutatePending } from "../../src/workspace/pending.js";
import { SodaError } from "../../src/errors.js";
import { TestRepo } from "./harness.js";
import { readUndoHistory, undoLast } from "../../src/journal/undo.js";

async function staged(repo: TestRepo) {
  const opened = await repo.open("edit", ["f.txt"], { content: "edited\n" });
  if (opened.status !== 0) {
    throw new Error(opened.stderr || opened.stdout);
  }
  repo.writeFile("f.txt", "edited\n");
  const ctx = { repoRoot: repo.cwd, workspaceDir: repo.workspaceRepoDir(), wtName: worktreeName(repo.cwd) };
  const head = readHeadDirect(repo.cwd);
  await stageOwnershipOperation(ctx, {
    operationId: randomUUID(), command: "revert", args: ["--", "f.txt"],
    sourcePending: createHash("sha256").update(fs.readFileSync(repo.workspacePendingPath())).digest("hex"),
    stagedPending: ownershipPendingRevision(repo.readPending()),
    head: { sha: head.sha, ref: head.ref }, refs: [],
    files: [{
      path: "f.txt", depotPath: "//depot/f.txt", beforeCheckpoint: null, afterCheckpoint: null,
      beforeOwners: ["default"], afterOwners: [], workBefore: Buffer.from("edited\n"),
      write: { before: Buffer.from("edited\n"), after: Buffer.from("base\n") },
    }],
  });
  return ctx;
}

describe("ownership operation mutation gates", () => {
  it("preserves staged metadata when an ordinary pending writer is called", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const ctx = await staged(repo);
      const before = fs.readFileSync(repo.workspacePendingPath()).toString();
      const code = await mutatePending(ctx.workspaceDir, ctx.wtName, (pending) => {
        pending.changelists.default.description = "changed";
      }).then(() => "accepted", (error: Error) => {
        if (!(error instanceof SodaError)) {
          throw error;
        }
        return error.code;
      });
      assert.deepEqual([code, fs.readFileSync(repo.workspacePendingPath()).toString(), repo.readFile("f.txt")],
        ["OWNERSHIP_RECOVERY_REQUIRED", before, "edited\n"]);
    } finally {
      repo.destroy();
    }
  });

  it("refuses an unrelated command before context discovery can change pending", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      await staged(repo);
      repo.writeFile("later.txt", "later\n");
      const before = fs.readFileSync(repo.workspacePendingPath()).toString();
      const result = await repo.runSd(["add", "later.txt"]);
      assert.deepEqual([result.status, JSON.parse(result.stdout).detail.code,
        fs.readFileSync(repo.workspacePendingPath()).toString(), repo.readFile("later.txt")],
      [1, "OWNERSHIP_RECOVERY_REQUIRED", before, "later\n"]);
    } finally {
      repo.destroy();
    }
  });

  it("keeps an active operation recoverable when review calls undo directly", async () => {
    const repo = new TestRepo({ seed: [["f.txt", "base\n", "seed"]] });
    try {
      const created = await repo.runSd(["change", "undo-fixture", "-d", "undo fixture"]);
      if (created.status !== 0) {
        throw new Error(created.stderr || created.stdout);
      }
      const ctx = await staged(repo);
      const eventId = readUndoHistory(ctx.workspaceDir).undo.at(-1)?.eventId;
      if (eventId === undefined) {
        throw new Error("fixture requires an undoable assignment");
      }
      const before = fs.readFileSync(repo.workspacePendingPath()).toString();
      const code = await undoLast({ ...ctx, homeDir: repo.home }, eventId).then(() => "accepted", (error: Error) => {
        if (!(error instanceof SodaError)) {
          throw error;
        }
        return error.code;
      });
      assert.deepEqual([code, fs.readFileSync(repo.workspacePendingPath()).toString(), repo.readFile("f.txt")],
        ["OWNERSHIP_RECOVERY_REQUIRED", before, "edited\n"]);
    } finally {
      repo.destroy();
    }
  });
});
