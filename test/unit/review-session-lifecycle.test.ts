import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import {
  tryBindReviewSession,
  tryDisposeBoundReviewSession,
  tryRefreshReviewSessionStructure,
} from "../../src/review/sessionLifecycle.js";
import { listReviewSessions, readReviewSessionStructure } from "../../src/review/sessionStore.js";
import { removeTempDir } from "../support/temp.js";

function makeInitializedRepo(): string {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-review-lifecycle-"));
  fs.mkdirSync(path.join(root, ".git"), { recursive: true });
  const workspaceDir = path.join(root, ".sd");
  fs.mkdirSync(workspaceDir, { recursive: true });
  fs.writeFileSync(path.join(workspaceDir, "meta.json"), `${JSON.stringify({ version: 1 })}\n`);
  fs.writeFileSync(path.join(workspaceDir, "repo-id"), "repo-lifecycle-test\n");
  return root;
}

test("tryBindReviewSession creates runtime and structure under unified sessions root", () => {
  const repoRoot = makeInitializedRepo();
  try {
    const bound = tryBindReviewSession({
      sessionId: "vdiff-worker-9",
      surface: "vdiff",
      cwd: repoRoot,
      runtime: {
        kind: "vdiff-worker",
        pid: process.pid,
        url: "http://127.0.0.1:9/",
        startedAt: "2026-08-14T02:00:00.000Z",
        heartbeatAt: "2026-08-14T02:00:00.000Z",
      },
      records: [
        {
          kind: "file",
          path: "src/a.ts",
          cl: "default",
          action: "edit",
          additions: 1,
          deletions: 0,
        },
      ],
      now: () => new Date("2026-08-14T02:00:00.000Z"),
    });

    assert.ok(bound);
    assert.equal(bound?.sessionId, "vdiff-worker-9");
    assert.ok(fs.existsSync(path.join(bound!.sessionDir, "manifest.json")));
    assert.ok(fs.existsSync(path.join(bound!.sessionDir, "runtime", "process.json")));
    assert.ok(fs.existsSync(path.join(bound!.sessionDir, "structure.json")));

    const listed = listReviewSessions({
      workspaceDir: bound!.workspaceDir,
      isProcessAlive: () => true,
    });
    assert.equal(listed.length, 1);
    assert.equal(listed[0]?.alive, true);
    assert.equal(listed[0]?.manifest.surface, "vdiff");

    tryRefreshReviewSessionStructure(bound, [
      {
        kind: "file",
        path: "src/b.ts",
        cl: "default",
        action: "add",
        additions: 2,
        deletions: 0,
      },
    ], () => new Date("2026-08-14T02:01:00.000Z"));
    const structure = readReviewSessionStructure(bound!.workspaceDir, bound!.sessionId);
    assert.ok(structure);
    assert.equal(structure?.files.some((f) => f.path === "src/b.ts"), true);

    tryDisposeBoundReviewSession(bound);
    assert.equal(listReviewSessions({ workspaceDir: bound!.workspaceDir }).length, 0);
  } finally {
    removeTempDir(repoRoot);
  }
});

test("tryBindReviewSession is a no-op outside an initialized soda workspace", () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-review-lifecycle-bare-"));
  try {
    fs.mkdirSync(path.join(root, ".git"), { recursive: true });
    const bound = tryBindReviewSession({
      sessionId: "tdiff-1",
      surface: "tdiff",
      cwd: root,
      runtime: {
        kind: "tdiff-process",
        pid: process.pid,
        startedAt: "2026-08-14T02:00:00.000Z",
        heartbeatAt: "2026-08-14T02:00:00.000Z",
      },
    });
    assert.equal(bound, null);
  } finally {
    removeTempDir(root);
  }
});
