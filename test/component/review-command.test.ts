import assert from "node:assert/strict";
import { test } from "node:test";
import {
  REVIEW_SESSION_SCHEMA_VERSION,
  createReviewSession,
  updateReviewSessionRuntime,
  writeReviewSessionStructure,
} from "../../src/review/sessionStore.js";
import { buildReviewSessionStructure } from "../../src/review/sessionStructure.js";
import type { VdiffRecord } from "../../src/review/records.js";
import { isRuntimeBoolean } from "../../src/domain/runtime-type.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

test("sd review list/show returns structure-first JSON envelope command review", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  // Force soda workspace adoption before writing the session artifact.
  const bootstrap = await repo.runSd(["status"]);
  assert.equal(bootstrap.status, 0, bootstrap.stderr || bootstrap.stdout);
  const workspaceDir = repoWorkspaceDir(repo.cwd);

  await repo.open("edit", ["a.txt"], { content: "pending\n" });
  createReviewSession({
    workspaceDir,
    repoRoot: repo.cwd,
    sessionId: "rev-1",
    surface: "vdiff",
    cwd: repo.cwd,
    now: () => new Date("2026-08-14T03:00:00.000Z"),
  });
  updateReviewSessionRuntime({
    workspaceDir,
    sessionId: "rev-1",
    runtime: {
      kind: "vdiff-worker",
      pid: process.pid,
      url: "http://127.0.0.1:9/",
      startedAt: "2026-08-14T03:00:00.000Z",
      heartbeatAt: "2026-08-14T03:00:01.000Z",
    },
  });
  writeReviewSessionStructure(
    workspaceDir,
    "rev-1",
    buildReviewSessionStructure({
      sessionId: "rev-1",
      records: [
        // SAFETY: fixture record matches VdiffRecord.
        {
          kind: "file",
          path: "a.txt",
          cl: "default",
          action: "edit",
          additions: 1,
          deletions: 1,
        } as VdiffRecord,
      ],
      generatedAt: "2026-08-14T03:00:02.000Z",
    }),
  );

  const listed = await repo.runSd(["review", "list"]);
  assert.equal(listed.status, 0, listed.stderr || listed.stdout);
  // SAFETY: the command output is the review list envelope asserted below.
  const listEnvelope = JSON.parse(listed.stdout) as {
    ok: boolean;
    command: string;
    data: Array<{ sessionId: string; alive: boolean }>;
  };
  assert.equal(listEnvelope.ok, true);
  assert.equal(listEnvelope.command, "review");
  assert.equal(listEnvelope.data.length, 1);
  assert.equal(listEnvelope.data[0]?.sessionId, "rev-1");
  assert.equal(listEnvelope.data[0]?.alive, true);

  const shown = await repo.runSd(["review", "show", "rev-1"]);
  assert.equal(shown.status, 0, shown.stderr || shown.stdout);
  // SAFETY: the command output is the review show envelope asserted below.
  const showEnvelope = JSON.parse(shown.stdout) as {
    ok: boolean;
    command: string;
    data: {
      sessionId: string;
      structure: { files: Array<{ path: string }> } | null;
      patch?: unknown;
    };
  };
  assert.equal(showEnvelope.command, "review");
  assert.equal(showEnvelope.data.sessionId, "rev-1");
  assert.equal(showEnvelope.data.structure?.files[0]?.path, "a.txt");
  assert.equal(showEnvelope.data.patch, undefined);

  const filtered = await repo.runSd(["review", "show", "rev-1", "-f", "a.txt"]);
  assert.equal(filtered.status, 0, filtered.stderr || filtered.stdout);
  // SAFETY: the command output is the filtered review show envelope asserted below.
  const filteredEnvelope = JSON.parse(filtered.stdout) as {
    data: { structure: { files: Array<{ path: string }> } };
  };
  assert.equal(filteredEnvelope.data.structure.files.length, 1);
});

test("sd review note creates a waiting anchored task", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  const bootstrap = await repo.runSd(["status"]);
  assert.equal(bootstrap.status, 0, bootstrap.stderr || bootstrap.stdout);
  const workspaceDir = repoWorkspaceDir(repo.cwd);

  createReviewSession({
    workspaceDir,
    repoRoot: repo.cwd,
    sessionId: "rev-note",
    surface: "vdiff",
    cwd: repo.cwd,
    now: () => new Date("2026-08-14T12:00:00.000Z"),
  });

  const noted = await repo.runSd([
    "review",
    "note",
    "rev-note",
    "-m",
    "tighten the null guard",
    "-f",
    "src/a.ts",
    "-l",
    "12",
  ]);
  assert.equal(noted.status, 0, noted.stderr || noted.stdout);
  // SAFETY: the command output is the review note envelope asserted below.
  const noteEnvelope = JSON.parse(noted.stdout) as {
    command: string;
    data: {
      op: string;
      openTaskCount: number;
      task: { state: string; body: string; anchor: { file: string; line: number } | null };
    };
  };
  assert.equal(noteEnvelope.command, "review");
  assert.equal(noteEnvelope.data.op, "note");
  assert.equal(noteEnvelope.data.openTaskCount, 1);
  assert.equal(noteEnvelope.data.task.state, "waiting");
  assert.equal(noteEnvelope.data.task.body, "tighten the null guard");
  assert.equal(noteEnvelope.data.task.anchor?.file, "src/a.ts");
  assert.equal(noteEnvelope.data.task.anchor?.line, 12);

  const missingBody = await repo.runSd(["review", "note", "rev-note"]);
  assert.notEqual(missingBody.status, 0);

  const badLine = await repo.runSd([
    "review",
    "note",
    "rev-note",
    "-m",
    "x",
    "-l",
    "3",
  ]);
  assert.notEqual(badLine.status, 0);
});

test("sd review navigate accepts when live runtime advertises navigate", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  const bootstrap = await repo.runSd(["status"]);
  assert.equal(bootstrap.status, 0, bootstrap.stderr || bootstrap.stdout);
  const workspaceDir = repoWorkspaceDir(repo.cwd);

  createReviewSession({
    workspaceDir,
    repoRoot: repo.cwd,
    sessionId: "rev-nav",
    surface: "vdiff",
    cwd: repo.cwd,
    now: () => new Date("2026-08-14T12:30:00.000Z"),
  });
  updateReviewSessionRuntime({
    workspaceDir,
    sessionId: "rev-nav",
    runtime: {
      kind: "vdiff-worker",
      pid: process.pid,
      url: "http://127.0.0.1:9/?token=test",
      startedAt: "2026-08-14T12:30:00.000Z",
      heartbeatAt: "2026-08-14T12:30:00.000Z",
      capabilities: ["navigate"],
    },
  });
  writeReviewSessionStructure(workspaceDir, "rev-nav", {
    schemaVersion: REVIEW_SESSION_SCHEMA_VERSION,
    sessionId: "rev-nav",
    generatedAt: "2026-08-14T12:30:00.000Z",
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

  const navigated = await repo.runSd([
    "review",
    "navigate",
    "rev-nav",
    "-f",
    "src/a.ts",
    "-l",
    "12",
  ]);
  assert.equal(navigated.status, 0, navigated.stderr || navigated.stdout);
  // SAFETY: the command output is the review navigate envelope asserted below.
  const envelope = JSON.parse(navigated.stdout) as {
    command: string;
    data: {
      op: string;
      status: string;
      capability: boolean;
      commandId: string | null;
      target: { file: string; line?: number } | null;
      notifiedWorker: boolean;
    };
  };
  assert.equal(envelope.command, "review");
  assert.equal(envelope.data.op, "navigate");
  assert.equal(envelope.data.status, "accepted");
  assert.equal(envelope.data.capability, true);
  assert.ok(envelope.data.commandId);
  assert.equal(envelope.data.target?.file, "src/a.ts");
  assert.equal(envelope.data.target?.line, 12);
  // Worker URL is a black hole; notify is best-effort and may be false.
  assert.equal(isRuntimeBoolean(envelope.data.notifiedWorker), true);

  const missingFile = await repo.runSd(["review", "navigate", "rev-nav"]);
  assert.notEqual(missingFile.status, 0);
});

test("sd review inbox/claim/reply/resolve drains a posted task", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  const bootstrap = await repo.runSd(["status"]);
  assert.equal(bootstrap.status, 0, bootstrap.stderr || bootstrap.stdout);
  const workspaceDir = repoWorkspaceDir(repo.cwd);

  createReviewSession({
    workspaceDir,
    repoRoot: repo.cwd,
    sessionId: "rev-tasks",
    surface: "vdiff",
    cwd: repo.cwd,
    now: () => new Date("2026-08-14T11:00:00.000Z"),
  });
  const { postReviewTask } = await import("../../src/review/taskJournal.js");
  postReviewTask({
    workspaceDir,
    sessionId: "rev-tasks",
    body: "please tighten the null guard",
    taskId: "t-null",
    actor: "human",
    now: () => new Date("2026-08-14T11:01:00.000Z"),
  });

  const inbox = await repo.runSd(["review", "inbox", "rev-tasks"]);
  assert.equal(inbox.status, 0, inbox.stderr || inbox.stdout);
  // SAFETY: the command output is the review inbox envelope asserted below.
  const inboxEnvelope = JSON.parse(inbox.stdout) as {
    command: string;
    data: { tasks: Array<{ taskId: string; state: string }>; openTaskCount: number };
  };
  assert.equal(inboxEnvelope.command, "review");
  assert.equal(inboxEnvelope.data.openTaskCount, 1);
  assert.equal(inboxEnvelope.data.tasks[0]?.taskId, "t-null");
  assert.equal(inboxEnvelope.data.tasks[0]?.state, "waiting");

  const claimed = await repo.runSd(["review", "claim", "-s", "rev-tasks"]);
  assert.equal(claimed.status, 0, claimed.stderr || claimed.stdout);
  // SAFETY: the command output is the review claim envelope asserted below.
  const claimEnvelope = JSON.parse(claimed.stdout) as {
    data: { op: string; task: { taskId: string; state: string } };
  };
  assert.equal(claimEnvelope.data.op, "claim");
  assert.equal(claimEnvelope.data.task.state, "claimed");

  const replied = await repo.runSd([
    "review",
    "reply",
    "t-null",
    "-s",
    "rev-tasks",
    "-m",
    "guard added",
  ]);
  assert.equal(replied.status, 0, replied.stderr || replied.stdout);

  const resolved = await repo.runSd([
    "review",
    "resolve",
    "t-null",
    "-s",
    "rev-tasks",
    "-m",
    "lgtm",
  ]);
  assert.equal(resolved.status, 0, resolved.stderr || resolved.stdout);
  // SAFETY: the command output is the review resolve envelope asserted below.
  const resolveEnvelope = JSON.parse(resolved.stdout) as {
    data: { openTaskCount: number; task: { state: string; status: string; messages: unknown[] } };
  };
  assert.equal(resolveEnvelope.data.openTaskCount, 0);
  assert.equal(resolveEnvelope.data.task.status, "resolved");
  assert.equal(resolveEnvelope.data.task.state, "resolved");
  assert.ok(Array.isArray(resolveEnvelope.data.task.messages));
});
