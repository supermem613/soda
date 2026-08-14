import assert from "node:assert/strict";
import { test } from "node:test";
import {
  createReviewSession,
  updateReviewSessionRuntime,
  writeReviewSessionStructure,
} from "../../src/review/sessionStore.js";
import { buildReviewSessionStructure } from "../../src/review/sessionStructure.js";
import type { VdiffRecord } from "../../src/review/records.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "../component/harness.js";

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
  const filteredEnvelope = JSON.parse(filtered.stdout) as {
    data: { structure: { files: Array<{ path: string }> } };
  };
  assert.equal(filteredEnvelope.data.structure.files.length, 1);
});
