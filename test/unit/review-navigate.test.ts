import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import {
  ackReviewNavigateCommand,
  readPendingReviewNavigate,
  requestReviewNavigate,
} from "../../src/review/navigate.js";
import {
  createReviewSession,
  updateReviewSessionRuntime,
  writeReviewSessionStructure,
  type ReviewSessionRuntime,
} from "../../src/review/sessionStore.js";
import { REVIEW_SESSION_SCHEMA_VERSION } from "../../src/review/sessionStore.js";
import { removeTempDir } from "../support/temp.js";

function makeWorkspace() {
  const repoRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-review-nav-"));
  const workspaceDir = path.join(repoRoot, ".sd");
  fs.mkdirSync(workspaceDir, { recursive: true });
  return { repoRoot, workspaceDir };
}

function seedLiveSession(
  workspaceDir: string,
  repoRoot: string,
  sessionId: string,
  capabilities?: string[],
): void {
  createReviewSession({
    workspaceDir,
    repoRoot,
    sessionId,
    surface: "vdiff",
    cwd: repoRoot,
    now: () => new Date("2026-08-14T10:00:00.000Z"),
  });
  const runtime: Omit<ReviewSessionRuntime, "schemaVersion"> = {
    kind: "vdiff-worker",
    pid: process.pid,
    url: "http://127.0.0.1:9/?token=test",
    startedAt: "2026-08-14T10:00:00.000Z",
    heartbeatAt: "2026-08-14T10:00:00.000Z",
  };
  if (capabilities) {
    runtime.capabilities = capabilities;
  }
  updateReviewSessionRuntime({
    workspaceDir,
    sessionId,
    runtime,
    now: () => new Date("2026-08-14T10:00:01.000Z"),
  });
  writeReviewSessionStructure(workspaceDir, sessionId, {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    sessionId,
    generatedAt: "2026-08-14T10:00:01.000Z",
    files: [
      {
        id: "f1",
        path: "src/a.ts",
        cl: "default",
        action: "edit",
        additions: 1,
        deletions: 0,
      },
    ],
  });
}

test("requestReviewNavigate accepts when live runtime advertises navigate", async () => {
  const { repoRoot, workspaceDir } = makeWorkspace();
  try {
    seedLiveSession(workspaceDir, repoRoot, "nav-1", ["navigate"]);
    const notified: string[] = [];
    const result = await requestReviewNavigate({
      workspaceDir,
      sessionId: "nav-1",
      file: "src/a.ts",
      line: 12,
      actor: "agent-x",
      isProcessAlive: () => true,
      notifyWorker: async (_url, command) => {
        notified.push(command.id);
        return true;
      },
      now: () => new Date("2026-08-14T10:02:00.000Z"),
    });
    assert.equal(result.status, "accepted");
    assert.equal(result.capability, true);
    assert.equal(result.notifiedWorker, true);
    assert.equal(result.target?.file, "src/a.ts");
    assert.equal(result.target?.line, 12);
    assert.ok(result.commandId);
    assert.deepEqual(notified, [result.commandId]);

    const pending = readPendingReviewNavigate(workspaceDir, "nav-1");
    assert.equal(pending?.id, result.commandId);
    assert.equal(pending?.status, "accepted");

    const applied = ackReviewNavigateCommand({
      workspaceDir,
      sessionId: "nav-1",
      commandId: result.commandId!,
      status: "applied",
      now: () => new Date("2026-08-14T10:02:01.000Z"),
    });
    assert.equal(applied?.status, "applied");
    assert.equal(readPendingReviewNavigate(workspaceDir, "nav-1"), null);
  } finally {
    removeTempDir(repoRoot);
  }
});

test("requestReviewNavigate is unavailable without navigate capability", async () => {
  const { repoRoot, workspaceDir } = makeWorkspace();
  try {
    seedLiveSession(workspaceDir, repoRoot, "nav-2");
    const result = await requestReviewNavigate({
      workspaceDir,
      sessionId: "nav-2",
      file: "src/a.ts",
      isProcessAlive: () => true,
      notifyWorker: async () => true,
    });
    assert.equal(result.status, "unavailable");
    assert.equal(result.capability, false);
    assert.match(result.reason ?? "", /does not advertise navigate/);
    assert.equal(readPendingReviewNavigate(workspaceDir, "nav-2"), null);
  } finally {
    removeTempDir(repoRoot);
  }
});

test("requestReviewNavigate fails when file is outside structure", async () => {
  const { repoRoot, workspaceDir } = makeWorkspace();
  try {
    seedLiveSession(workspaceDir, repoRoot, "nav-3", ["navigate"]);
    const result = await requestReviewNavigate({
      workspaceDir,
      sessionId: "nav-3",
      file: "src/missing.ts",
      isProcessAlive: () => true,
      notifyWorker: async () => true,
    });
    assert.equal(result.status, "failed");
    assert.match(result.reason ?? "", /not in review structure/);
  } finally {
    removeTempDir(repoRoot);
  }
});
