import { test } from "node:test";
import assert from "node:assert/strict";
import os from "node:os";
import path from "node:path";

import { fs } from "../../src/platform/hostFs.js";
import { writeUndoSnapshot } from "../../src/journal/undo.js";

function createTempRepoContext() {
  const rootDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "undo-snapshot-")));
  const repoRoot = path.join(rootDir, "repo");
  const homeDir = path.join(rootDir, "home");
  const workspaceDir = path.join(repoRoot, ".sd");

  fs.mkdirSync(repoRoot, { recursive: true });
  fs.mkdirSync(homeDir, { recursive: true });
  fs.mkdirSync(path.join(repoRoot, ".git"), { recursive: true });
  fs.mkdirSync(path.join(workspaceDir, "worktrees", "main"), { recursive: true });
  fs.writeFileSync(path.join(repoRoot, ".git", "HEAD"), "ref: refs/heads/main\n", "utf8");

  return { rootDir, repoRoot, workspaceDir, wtName: "main", homeDir };
}

test("undo snapshots exclude registered atomic temp residue", () => {
  const { rootDir, repoRoot, workspaceDir, wtName, homeDir } = createTempRepoContext();
  try {
    const streamsPath = path.join(workspaceDir, "streams.json");
    const residuePath = path.join(workspaceDir, "streams.json.tmp.12345.1700000000000");
    fs.writeFileSync(streamsPath, JSON.stringify({ schemaVersion: 4, streams: { default: { name: "default", createdAt: new Date(0).toISOString() } }, current: {} }, null, 2) + "\n", "utf8");
    fs.writeFileSync(residuePath, "registered residue\n", "utf8");

    const snapshot = writeUndoSnapshot(
      {
        repoRoot,
        workspaceDir,
        wtName,
        homeDir,
      },
      "evt-1",
      "before",
    );

    assert.ok(fs.existsSync(path.join(snapshot.file, "workspace", "streams.json")), "expected legitimate streams.json to be captured in the snapshot");
    assert.equal(
      fs.existsSync(path.join(snapshot.file, "workspace", "streams.json.tmp.12345.1700000000000")),
      false,
      "undo snapshot excludes registered atomic temp residue",
    );
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});

test("undo snapshots exclude the repository Soda workspace from pending worktree payloads", () => {
  const { rootDir, repoRoot, workspaceDir, wtName, homeDir } = createTempRepoContext();
  try {
    const userPath = path.join(repoRoot, "user.txt");
    const sidecarPath = path.join(workspaceDir, "worktrees", wtName, "sidecar.txt");
    fs.writeFileSync(userPath, "user content\n", "utf8");
    fs.writeFileSync(sidecarPath, "Soda state\n", "utf8");
    fs.writeFileSync(
      path.join(workspaceDir, "worktrees", wtName, "pending.json"),
      JSON.stringify({
        version: 2,
        changelists: {
          default: {
            description: "test",
            files: [
              {
                workspacePath: userPath,
                depotPath: "//repo/user.txt",
                action: "add",
                type: "text",
                haveRev: "0",
                openedAt: new Date(0).toISOString(),
              },
              {
                workspacePath: sidecarPath,
                depotPath: "//repo/.sd/worktrees/main/sidecar.txt",
                action: "add",
                type: "text",
                haveRev: "0",
                openedAt: new Date(0).toISOString(),
              },
            ],
            createdAt: new Date(0).toISOString(),
            updatedAt: new Date(0).toISOString(),
          },
        },
      }, null, 2),
      "utf8",
    );

    const snapshot = writeUndoSnapshot(
      {
        repoRoot,
        workspaceDir,
        wtName,
        homeDir,
      },
      "evt-sidecar",
      "before",
    );
    const manifest = /* SAFETY: asserted as { worktreeFiles: number }. */ JSON.parse(
      fs.readFileSync(path.join(snapshot.file, "manifest.json"), "utf8"),
    ) as {
      worktreeFiles: number;
    };

    assert.ok(fs.existsSync(path.join(snapshot.file, "worktree", "user.txt")), "expected the user file in the snapshot");
    assert.equal(
      fs.existsSync(path.join(snapshot.file, "worktree", ".sd", "worktrees", "main", "sidecar.txt")),
      false,
      "the repository Soda workspace must not enter the snapshot",
    );
    assert.equal(manifest.worktreeFiles, 1, "the snapshot must contain exactly one user worktree file");
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});
