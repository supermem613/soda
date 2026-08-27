import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { buildContext } from "../../src/context.js";
import {
  beginUndoCapture,
  createUndoWorktreeRecorder,
  finishUndoCapture,
  readUndoHistory,
  undoLast,
} from "../../src/journal/undo.js";
import { fs } from "../../src/platform/hostFs.js";
import { mutatePending } from "../../src/workspace/pending.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { worktreeName } from "../../src/git/head.js";
import { TestRepo } from "./harness.js";

const PENDING_FILE_COUNT = 200;

interface SnapshotManifest {
  stateHash: string;
  worktreeFiles: number;
}

function snapshotManifest(file: string): SnapshotManifest {
  return /* SAFETY: asserted as SnapshotManifest. */ JSON.parse(fs.readFileSync(path.join(file, "manifest.json"), "utf8")) as SnapshotManifest;
}

async function createRepoWithRawPendingFiles(): Promise<{
  repo: TestRepo;
  workspaceDir: string;
  wtName: string;
  files: string[];
}> {
  const repo = new TestRepo({
    seed: [["tracked.txt", "base\n", "base"]],
  });
  const initialized = await repo.runSd(["init"]);
  assert.equal(initialized.status, 0, initialized.stderr || initialized.stdout);

  const files = Array.from({ length: PENDING_FILE_COUNT }, (_, index) => `pending-${index}.txt`);
  for (const rel of files) {
    repo.writeFile(rel, "pending\n");
  }

  return {
    repo,
    workspaceDir: repoWorkspaceDir(repo.cwd),
    wtName: worktreeName(repo.cwd),
    files,
  };
}

async function settledWorktreeFileCount(command?: "submit"): Promise<{
  worktreeFiles: number;
  fixtureFiles: number;
}> {
  const { repo, workspaceDir, wtName, files } = await createRepoWithRawPendingFiles();
  const eventId = command === undefined ? "recorder-default-event" : "recorder-submit-event";
  try {
    const context = { repoRoot: repo.cwd, workspaceDir, wtName, homeDir: repo.home };
    const capture = beginUndoCapture(
      context,
      "submit",
      ["submit", "-d", "scope parity"],
      eventId,
    );
    assert.equal(capture.eligible, true, capture.reason);
    assert.ok(capture.before);

    const recorder = command === undefined
      ? createUndoWorktreeRecorder(context, eventId)
      : createUndoWorktreeRecorder(context, eventId, command);
    await buildContext({
      cwd: repo.cwd,
      globals: {
        workingDir: repo.cwd,
        undoWorktreeRecorder: recorder,
      },
      mutate: true,
    });

    return {
      worktreeFiles: snapshotManifest(capture.before.file).worktreeFiles,
      fixtureFiles: files.length,
    };
  } finally {
    repo.destroy();
  }
}

async function recordScopedSubmit(
  repo: TestRepo,
  workspaceDir: string,
  wtName: string,
  eventId: string,
): Promise<{
  before: { file: string; stateHash: string };
  operation: ReturnType<typeof readUndoHistory>["undo"][number];
}> {
  const capture = beginUndoCapture(
    { repoRoot: repo.cwd, workspaceDir, wtName, homeDir: repo.home },
    "submit",
    ["submit", "-d", "scope parity"],
    eventId,
  );
  assert.equal(capture.eligible, true, capture.reason);
  assert.ok(capture.before);

  const recorder = createUndoWorktreeRecorder(
    { repoRoot: repo.cwd, workspaceDir, wtName, homeDir: repo.home },
    eventId,
    "submit",
  );
  await buildContext({
    cwd: repo.cwd,
    globals: {
      workingDir: repo.cwd,
      undoWorktreeRecorder: recorder,
    },
    mutate: true,
  });

  await mutatePending(workspaceDir, wtName, (pending) => {
    pending.changelists.default!.description = "scoped submit after";
  });

  const finished = finishUndoCapture(
    { repoRoot: repo.cwd, workspaceDir, wtName, homeDir: repo.home },
    eventId,
    "submit",
    ["submit", "-d", "scope parity"],
    wtName,
    "ok",
    capture,
    recorder.entries(),
    { rewritten: recorder.settled(), failure: recorder.failure() },
  );
  assert.equal(finished.eligible, true, finished.reason);
  assert.ok(finished.snapshot);

  const history = readUndoHistory(workspaceDir);
  const operation = history.undo.at(-1);
  assert.ok(operation);
  assert.equal(operation.eventId, eventId);
  const after = snapshotManifest(operation.after.file);
  assert.equal(operation.after.stateHash, after.stateHash);

  return {
    before: operation.before,
    operation,
  };
}

describe("submit scoped undo parity", () => {
  it("recorder-default: omitted command keeps full capture while submit stays scoped", async () => {
    const omitted = await settledWorktreeFileCount();
    const explicitSubmit = await settledWorktreeFileCount("submit");

    assert.equal(omitted.worktreeFiles, omitted.fixtureFiles);
    assert.equal(explicitSubmit.worktreeFiles, explicitSubmit.fixtureFiles - explicitSubmit.fixtureFiles);
  });

  it("scope-parity: keeps submit's before snapshot scoped across the context-build settle", async () => {
    const { repo, workspaceDir, wtName } = await createRepoWithRawPendingFiles();
    const eventId = "scope-settle-event";
    try {
      const capture = beginUndoCapture(
        { repoRoot: repo.cwd, workspaceDir, wtName, homeDir: repo.home },
        "submit",
        ["submit", "-d", "scope parity"],
        eventId,
      );
      assert.equal(capture.eligible, true, capture.reason);
      assert.ok(capture.before);

      const recorder = createUndoWorktreeRecorder(
        { repoRoot: repo.cwd, workspaceDir, wtName, homeDir: repo.home },
        eventId,
        "submit",
      );
      await buildContext({
        cwd: repo.cwd,
        globals: {
          workingDir: repo.cwd,
          undoWorktreeRecorder: recorder,
        },
        mutate: true,
      });

      const manifest = snapshotManifest(capture.before.file);
      assert.equal(
        manifest.worktreeFiles,
        0,
        `Settle manifest.worktreeFiles ${manifest.worktreeFiles} vs 0; observed count=${PENDING_FILE_COUNT}`,
      );
      assert.equal(repo.readPending().changelists.default!.files.length, PENDING_FILE_COUNT);

      const finished = finishUndoCapture(
        { repoRoot: repo.cwd, workspaceDir, wtName, homeDir: repo.home },
        eventId,
        "submit",
        ["submit", "-d", "scope parity"],
        wtName,
        "ok",
        capture,
        recorder.entries(),
        { rewritten: recorder.settled(), failure: recorder.failure() },
      );
      assert.equal(finished.eligible, false);
      assert.equal(finished.reason, "no undo record because state did not change");
    } finally {
      repo.destroy();
    }
  });

  it("scope-parity: keeps submit's history guard scoped after the context-build settle", async () => {
    const { repo, workspaceDir, wtName } = await createRepoWithRawPendingFiles();
    const eventId = "scope-history-event";
    try {
      const { before, operation } = await recordScopedSubmit(repo, workspaceDir, wtName, eventId);
      assert.equal(before.stateHash, snapshotManifest(before.file).stateHash);

      const preview = await undoLast(
        { repoRoot: repo.cwd, workspaceDir, wtName, homeDir: repo.home },
        operation.eventId,
        true,
      );
      assert.equal(
        preview.wouldStashDrift === true,
        false,
        `History guard drift ${preview.wouldStashDrift === true} vs false`,
      );
    } finally {
      repo.destroy();
    }
  });

  it("drift-control: durable workspace mutation remains visible to the history guard", async () => {
    const { repo, workspaceDir, wtName } = await createRepoWithRawPendingFiles();
    const eventId = "scope-control-event";
    try {
      const { operation } = await recordScopedSubmit(repo, workspaceDir, wtName, eventId);
      await mutatePending(workspaceDir, wtName, (pending) => {
        pending.changelists.default!.description = "durable drift";
      });

      const preview = await undoLast(
        { repoRoot: repo.cwd, workspaceDir, wtName, homeDir: repo.home },
        operation.eventId,
        true,
      );
      assert.equal(preview.wouldStashDrift === true, true);
    } finally {
      repo.destroy();
    }
  });
});
