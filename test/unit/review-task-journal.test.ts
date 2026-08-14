import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { createReviewSession, readReviewSession } from "../../src/review/sessionStore.js";
import {
  ReviewTaskConflictError,
  ReviewTaskStateError,
  abandonReviewTask,
  claimReviewTask,
  listReviewTasks,
  reviewThreadRevision,
  normalizeReviewTaskAnchor,
  postReviewTask,
  releaseReviewTask,
  replyReviewTask,
  resolveReviewTask,
} from "../../src/review/taskJournal.js";
import { removeTempDir } from "../support/temp.js";

function makeWorkspace(): { repoRoot: string; workspaceDir: string } {
  const repoRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-review-tasks-"));
  const workspaceDir = path.join(repoRoot, ".sd");
  fs.mkdirSync(workspaceDir, { recursive: true });
  return { repoRoot, workspaceDir };
}

function seedSession(workspaceDir: string, repoRoot: string, sessionId = "sess-1"): void {
  createReviewSession({
    workspaceDir,
    repoRoot,
    sessionId,
    surface: "vdiff",
    cwd: repoRoot,
    now: () => new Date("2026-08-14T10:00:00.000Z"),
  });
}

test("normalizeReviewTaskAnchor requires file for line/hunk", () => {
  assert.deepEqual(normalizeReviewTaskAnchor({ file: "a.ts", line: 4 }), {
    file: "a.ts",
    line: 4,
  });
  assert.equal(normalizeReviewTaskAnchor({}), undefined);
  assert.throws(() => normalizeReviewTaskAnchor({ line: 2 }), /require -f/);
  assert.throws(() => normalizeReviewTaskAnchor({ file: "a.ts", line: 0 }), /positive integer/);
});

test("thread messages fold human/agent turns with active/resolved/abandoned", () => {
  const { repoRoot, workspaceDir } = makeWorkspace();
  try {
    seedSession(workspaceDir, repoRoot);
    const created = postReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      body: "fix the null check",
      taskId: "t-1",
      actor: "human",
      anchor: { file: "src/a.ts", line: 12 },
      now: () => new Date("2026-08-14T10:01:00.000Z"),
    });
    assert.equal(created.status, "active");
    assert.equal(created.state, "waiting");
    assert.equal(created.queue, "waiting");
    assert.equal(created.needsAgent, true);
    assert.equal(created.messages.length, 1);
    assert.equal(created.body, "fix the null check");
    assert.equal(readReviewSession(workspaceDir, "sess-1")?.manifest.openTaskCount, 1);

    const claimed = claimReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      actor: "agent-a",
      now: () => new Date("2026-08-14T10:02:00.000Z"),
    });
    assert.equal(claimed.taskId, "t-1");
    assert.equal(claimed.status, "active");
    assert.equal(claimed.state, "claimed");
    assert.equal(claimed.claimedBy, "agent-a");
    assert.equal(claimed.needsAgent, false);

    const replied = replyReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      taskId: "t-1",
      message: "patched and tested",
      actor: "agent-a",
      now: () => new Date("2026-08-14T10:03:00.000Z"),
    });
    assert.equal(replied.status, "active");
    assert.equal(replied.queue, "claimed");
    assert.equal(replied.messages.length, 2);
    assert.equal(replied.lastMessage, "patched and tested");
    assert.equal(replied.lastRole, "agent");
    assert.equal(replied.needsAgent, false);

    const followUp = postReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      taskId: "t-1",
      body: "also cover the empty string",
      actor: "human",
      now: () => new Date("2026-08-14T10:03:30.000Z"),
    });
    assert.equal(followUp.messages.length, 3);
    assert.equal(followUp.lastRole, "human");
    assert.equal(followUp.claimedBy, "agent-a");

    const replied2 = replyReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      taskId: "t-1",
      message: "empty string covered",
      actor: "agent-a",
      now: () => new Date("2026-08-14T10:03:45.000Z"),
    });
    assert.equal(replied2.messages.length, 4);

    const resolved = resolveReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      taskId: "t-1",
      message: "done",
      actor: "human",
      now: () => new Date("2026-08-14T10:04:00.000Z"),
    });
    assert.equal(resolved.status, "resolved");
    assert.equal(resolved.state, "resolved");
    assert.equal(readReviewSession(workspaceDir, "sess-1")?.manifest.openTaskCount, 0);

    const reopened = postReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      taskId: "t-1",
      body: "one more edge case",
      actor: "human",
      now: () => new Date("2026-08-14T10:05:00.000Z"),
    });
    assert.equal(reopened.status, "active");
    assert.equal(reopened.state, "waiting");
    assert.equal(reopened.needsAgent, true);
    assert.equal(reopened.messages.length, 5);
    assert.equal(readReviewSession(workspaceDir, "sess-1")?.manifest.openTaskCount, 1);

    const abandoned = abandonReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      taskId: "t-1",
      message: "out of scope",
      actor: "human",
      now: () => new Date("2026-08-14T10:06:00.000Z"),
    });
    assert.equal(abandoned.status, "abandoned");
    assert.equal(abandoned.state, "abandoned");
    assert.equal(readReviewSession(workspaceDir, "sess-1")?.manifest.openTaskCount, 0);

    const active = listReviewTasks({ workspaceDir, sessionId: "sess-1", state: "active" });
    assert.equal(active.length, 0);
    const abandonedList = listReviewTasks({ workspaceDir, sessionId: "sess-1", state: "abandoned" });
    assert.equal(abandonedList.length, 1);
  } finally {
    removeTempDir(repoRoot);
  }
});

test("claim is exclusive; release returns thread to waiting when last speaker is human", () => {
  const { repoRoot, workspaceDir } = makeWorkspace();
  try {
    seedSession(workspaceDir, repoRoot);
    postReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      body: "one",
      taskId: "t-1",
      now: () => new Date("2026-08-14T10:01:00.000Z"),
    });
    claimReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      taskId: "t-1",
      actor: "agent-a",
      now: () => new Date("2026-08-14T10:02:00.000Z"),
    });
    assert.throws(
      () =>
        claimReviewTask({
          workspaceDir,
          sessionId: "sess-1",
          taskId: "t-1",
          actor: "agent-b",
        }),
      ReviewTaskStateError,
    );
    const released = releaseReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      taskId: "t-1",
      reason: "need more context",
      actor: "agent-a",
      now: () => new Date("2026-08-14T10:03:00.000Z"),
    });
    assert.equal(released.status, "active");
    assert.equal(released.state, "waiting");
    assert.equal(released.lastReason, "need more context");
    const reclaimed = claimReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      taskId: "t-1",
      actor: "agent-b",
      now: () => new Date("2026-08-14T10:04:00.000Z"),
    });
    assert.equal(reclaimed.claimedBy, "agent-b");
  } finally {
    removeTempDir(repoRoot);
  }
});

test("if-match rejects stale session rev", () => {
  const { repoRoot, workspaceDir } = makeWorkspace();
  try {
    seedSession(workspaceDir, repoRoot);
    postReviewTask({
      workspaceDir,
      sessionId: "sess-1",
      body: "one",
      taskId: "t-1",
      now: () => new Date("2026-08-14T10:01:00.000Z"),
    });
    const rev = readReviewSession(workspaceDir, "sess-1")?.manifest.rev ?? -1;
    assert.throws(
      () =>
        claimReviewTask({
          workspaceDir,
          sessionId: "sess-1",
          taskId: "t-1",
          ifMatchRev: rev - 1,
        }),
      ReviewTaskConflictError,
    );
  } finally {
    removeTempDir(repoRoot);
  }
});

test("reviewThreadRevision counts journal events", () => {
  const { repoRoot, workspaceDir } = makeWorkspace();
  try {
    seedSession(workspaceDir, repoRoot, "sess-rev");
    assert.equal(reviewThreadRevision(workspaceDir, "sess-rev"), 0);
    postReviewTask({
      workspaceDir,
      sessionId: "sess-rev",
      body: "hello",
      now: () => new Date("2026-08-14T12:00:00.000Z"),
    });
    assert.equal(reviewThreadRevision(workspaceDir, "sess-rev"), 1);
  } finally {
    removeTempDir(repoRoot);
  }
});
