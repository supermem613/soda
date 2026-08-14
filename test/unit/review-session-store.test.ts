import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import {
  REVIEW_SESSION_SCHEMA_VERSION,
  clearReviewSessionRuntime,
  createReviewSession,
  disposeReviewSession,
  listReviewSessions,
  readReviewSession,
  reclaimReviewSessions,
  reviewSessionDir,
  reviewSessionsRoot,
  scanReviewSessionsForReclaim,
  updateReviewSessionRuntime,
  type ReviewSessionManifest,
} from "../../src/review/sessionStore.js";
import { removeTempDir } from "../support/temp.js";

function makeWorkspace(): string {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-review-session-"));
  const workspaceDir = path.join(root, ".sd");
  fs.mkdirSync(workspaceDir, { recursive: true });
  return root;
}

test("createReviewSession writes unified artifact layout under .sd/review/sessions/<id>", () => {
  const repoRoot = makeWorkspace();
  const workspaceDir = path.join(repoRoot, ".sd");
  try {
    const created = createReviewSession({
      workspaceDir,
      repoRoot,
      sessionId: "sess-a",
      surface: "vdiff",
      cwd: repoRoot,
      now: () => new Date("2026-08-14T01:00:00.000Z"),
    });

    assert.equal(created.sessionId, "sess-a");
    assert.equal(created.dir, reviewSessionDir(workspaceDir, "sess-a"));
    assert.equal(reviewSessionsRoot(workspaceDir), path.join(workspaceDir, "review", "sessions"));

    const manifestPath = path.join(created.dir, "manifest.json");
    const journalPath = path.join(created.dir, "journal.ndjson");
    assert.ok(fs.existsSync(manifestPath));
    assert.ok(fs.existsSync(journalPath));
    assert.ok(fs.existsSync(path.join(created.dir, "runtime")));
    assert.ok(fs.existsSync(path.join(created.dir, "logs")));

    const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf8")) as ReviewSessionManifest;
    assert.equal(manifest.schemaVersion, REVIEW_SESSION_SCHEMA_VERSION);
    assert.equal(manifest.sessionId, "sess-a");
    assert.equal(manifest.surface, "vdiff");
    assert.equal(manifest.status, "running");
    assert.equal(manifest.openTaskCount, 0);
    assert.equal(manifest.rev, 0);
    assert.equal(manifest.repoRoot, repoRoot);
    assert.equal(manifest.createdAt, "2026-08-14T01:00:00.000Z");
    assert.equal(fs.readFileSync(journalPath, "utf8"), "");
  } finally {
    removeTempDir(repoRoot);
  }
});

test("updateReviewSessionRuntime writes runtime and list reports liveness from pid probe", () => {
  const repoRoot = makeWorkspace();
  const workspaceDir = path.join(repoRoot, ".sd");
  try {
    createReviewSession({
      workspaceDir,
      repoRoot,
      sessionId: "live-1",
      surface: "tdiff",
      cwd: repoRoot,
      now: () => new Date("2026-08-14T01:00:00.000Z"),
    });
    updateReviewSessionRuntime({
      workspaceDir,
      sessionId: "live-1",
      runtime: {
        kind: "tdiff-process",
        pid: process.pid,
        startedAt: "2026-08-14T01:00:00.000Z",
        heartbeatAt: "2026-08-14T01:00:05.000Z",
      },
      now: () => new Date("2026-08-14T01:00:05.000Z"),
    });

    const listed = listReviewSessions({
      workspaceDir,
      isProcessAlive: (pid) => pid === process.pid,
    });
    assert.equal(listed.length, 1);
    assert.equal(listed[0]?.sessionId, "live-1");
    assert.equal(listed[0]?.alive, true);
    assert.equal(listed[0]?.runtime?.pid, process.pid);
    assert.equal(listed[0]?.runtime?.kind, "tdiff-process");

    const dead = listReviewSessions({
      workspaceDir,
      isProcessAlive: () => false,
    });
    assert.equal(dead[0]?.alive, false);
  } finally {
    removeTempDir(repoRoot);
  }
});

test("disposeReviewSession deletes session when no open tasks; suspends when tasks remain", () => {
  const repoRoot = makeWorkspace();
  const workspaceDir = path.join(repoRoot, ".sd");
  try {
    createReviewSession({
      workspaceDir,
      repoRoot,
      sessionId: "clean-me",
      surface: "vdiff",
      cwd: repoRoot,
      now: () => new Date("2026-08-14T01:00:00.000Z"),
    });
    updateReviewSessionRuntime({
      workspaceDir,
      sessionId: "clean-me",
      runtime: {
        kind: "vdiff-worker",
        pid: 999_001,
        url: "http://127.0.0.1:9/",
        startedAt: "2026-08-14T01:00:00.000Z",
        heartbeatAt: "2026-08-14T01:00:00.000Z",
      },
    });

    const disposed = disposeReviewSession({
      workspaceDir,
      sessionId: "clean-me",
      now: () => new Date("2026-08-14T01:02:00.000Z"),
    });
    assert.equal(disposed.outcome, "deleted");
    assert.equal(fs.existsSync(reviewSessionDir(workspaceDir, "clean-me")), false);

    createReviewSession({
      workspaceDir,
      repoRoot,
      sessionId: "keep-tasks",
      surface: "vdiff",
      cwd: repoRoot,
      openTaskCount: 2,
      now: () => new Date("2026-08-14T01:03:00.000Z"),
    });
    updateReviewSessionRuntime({
      workspaceDir,
      sessionId: "keep-tasks",
      runtime: {
        kind: "vdiff-worker",
        pid: 999_002,
        startedAt: "2026-08-14T01:03:00.000Z",
        heartbeatAt: "2026-08-14T01:03:00.000Z",
      },
    });

    const suspended = disposeReviewSession({
      workspaceDir,
      sessionId: "keep-tasks",
      now: () => new Date("2026-08-14T01:04:00.000Z"),
    });
    assert.equal(suspended.outcome, "suspended");
    const kept = readReviewSession(workspaceDir, "keep-tasks");
    assert.ok(kept);
    assert.equal(kept.manifest.status, "suspended");
    assert.equal(kept.manifest.openTaskCount, 2);
    assert.equal(kept.runtime, null);
    assert.ok(fs.existsSync(path.join(kept.dir, "journal.ndjson")));
  } finally {
    removeTempDir(repoRoot);
  }
});

test("clearReviewSessionRuntime removes runtime without deleting the session dir", () => {
  const repoRoot = makeWorkspace();
  const workspaceDir = path.join(repoRoot, ".sd");
  try {
    createReviewSession({
      workspaceDir,
      repoRoot,
      sessionId: "runtime-only",
      surface: "tdiff",
      cwd: repoRoot,
    });
    updateReviewSessionRuntime({
      workspaceDir,
      sessionId: "runtime-only",
      runtime: {
        kind: "tdiff-process",
        pid: process.pid,
        startedAt: "2026-08-14T01:00:00.000Z",
        heartbeatAt: "2026-08-14T01:00:00.000Z",
      },
    });
    clearReviewSessionRuntime(workspaceDir, "runtime-only");
    const session = readReviewSession(workspaceDir, "runtime-only");
    assert.ok(session);
    assert.equal(session.runtime, null);
    assert.equal(session.manifest.status, "running");
  } finally {
    removeTempDir(repoRoot);
  }
});

test("readReviewSession returns null for unknown id and rejects wrong schema loudly", () => {
  const repoRoot = makeWorkspace();
  const workspaceDir = path.join(repoRoot, ".sd");
  try {
    assert.equal(readReviewSession(workspaceDir, "missing"), null);

    const dir = reviewSessionDir(workspaceDir, "bad-schema");
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(
      path.join(dir, "manifest.json"),
      `${JSON.stringify({ schemaVersion: 99, sessionId: "bad-schema" })}\n`,
      "utf8",
    );
    assert.throws(
      () => readReviewSession(workspaceDir, "bad-schema"),
      /schemaVersion/,
    );
  } finally {
    removeTempDir(repoRoot);
  }
});

test("doctor reclaim deletes dead sessions, keeps live and suspended open-task journals", () => {
  const repoRoot = makeWorkspace();
  const workspaceDir = path.join(repoRoot, ".sd");
  try {
    createReviewSession({
      workspaceDir,
      repoRoot,
      sessionId: "live-keep",
      surface: "vdiff",
      cwd: repoRoot,
    });
    updateReviewSessionRuntime({
      workspaceDir,
      sessionId: "live-keep",
      runtime: {
        kind: "vdiff-worker",
        pid: process.pid,
        startedAt: "2026-08-14T03:00:00.000Z",
        heartbeatAt: "2026-08-14T03:00:00.000Z",
      },
    });

    createReviewSession({
      workspaceDir,
      repoRoot,
      sessionId: "dead-delete",
      surface: "vdiff",
      cwd: repoRoot,
    });
    updateReviewSessionRuntime({
      workspaceDir,
      sessionId: "dead-delete",
      runtime: {
        kind: "vdiff-worker",
        pid: 999_901,
        startedAt: "2026-08-14T03:00:00.000Z",
        heartbeatAt: "2026-08-14T03:00:00.000Z",
      },
    });

    createReviewSession({
      workspaceDir,
      repoRoot,
      sessionId: "open-tasks",
      surface: "tdiff",
      cwd: repoRoot,
      openTaskCount: 1,
    });
    disposeReviewSession({ workspaceDir, sessionId: "open-tasks" });

    const badDir = reviewSessionDir(workspaceDir, "broken");
    fs.mkdirSync(badDir, { recursive: true });
    fs.writeFileSync(path.join(badDir, "manifest.json"), "{not-json\n", "utf8");

    const isProcessAlive = (pid: number): boolean => pid === process.pid;
    const scan = scanReviewSessionsForReclaim({ workspaceDir, isProcessAlive });
    assert.equal(scan.liveCount, 1);
    assert.equal(scan.suspendedCount, 1);
    assert.equal(scan.deadCount, 1);
    assert.equal(scan.malformedCount, 1);

    const fixed = reclaimReviewSessions({ workspaceDir, fix: true, isProcessAlive });
    assert.ok(fixed.removed.includes("dead-delete"));
    assert.ok(fixed.removed.includes("broken"));
    assert.equal(fs.existsSync(reviewSessionDir(workspaceDir, "live-keep")), true);
    assert.equal(fs.existsSync(reviewSessionDir(workspaceDir, "open-tasks")), true);
    assert.equal(fs.existsSync(reviewSessionDir(workspaceDir, "dead-delete")), false);
    assert.equal(fs.existsSync(reviewSessionDir(workspaceDir, "broken")), false);
  } finally {
    removeTempDir(repoRoot);
  }
});
