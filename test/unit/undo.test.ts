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
        version: 3,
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

test("sidequest payload changes preserve undo snapshot identity", () => {
  const { rootDir, repoRoot, workspaceDir, wtName, homeDir } = createTempRepoContext();
  try {
    const streamsBytes = JSON.stringify({
      schemaVersion: 4,
      streams: { default: { name: "default", createdAt: new Date(0).toISOString() } },
      current: {},
    }, null, 2) + "\n";
    fs.writeFileSync(path.join(workspaceDir, "streams.json"), streamsBytes, "utf8");

    const exampleDir = path.join(workspaceDir, "sidequests", "sample", "node_modules", "example");
    const firstPayloadPath = path.join(exampleDir, "index.js");
    fs.mkdirSync(exampleDir, { recursive: true });
    fs.writeFileSync(firstPayloadPath, "module.exports = 'first payload';\n", "utf8");

    const ctx = { repoRoot, workspaceDir, wtName, homeDir };
    const first = writeUndoSnapshot(ctx, "evt-sidequest-payload-1", "before");

    fs.writeFileSync(firstPayloadPath, "module.exports = 'mutated payload';\n", "utf8");
    const secondPayloadDir = path.join(workspaceDir, "sidequests", "sample", "node_modules", "another-example");
    fs.mkdirSync(secondPayloadDir, { recursive: true });
    fs.writeFileSync(path.join(secondPayloadDir, "index.js"), "module.exports = 'added payload';\n", "utf8");

    const second = writeUndoSnapshot(ctx, "evt-sidequest-payload-2", "before");

    assert.equal(second.stateHash, first.stateHash, "sidequest payload must not change undo snapshot identity");

    const firstManifest = /* SAFETY: asserted as { workspaceFiles: number }. */ JSON.parse(
      fs.readFileSync(path.join(first.file, "manifest.json"), "utf8"),
    ) as {
      workspaceFiles: number;
    };
    const secondManifest = /* SAFETY: asserted as { workspaceFiles: number }. */ JSON.parse(
      fs.readFileSync(path.join(second.file, "manifest.json"), "utf8"),
    ) as {
      workspaceFiles: number;
    };
    assert.equal(secondManifest.workspaceFiles, firstManifest.workspaceFiles);
    assert.equal(fs.readFileSync(path.join(first.file, "workspace", "streams.json"), "utf8"), streamsBytes);
    assert.equal(fs.readFileSync(path.join(second.file, "workspace", "streams.json"), "utf8"), streamsBytes);
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});

test("linked Git-marker payloads do not change undo snapshot identity", () => {
  const { rootDir, repoRoot, workspaceDir, wtName, homeDir } = createTempRepoContext();
  try {
    const streamsBytes = JSON.stringify({
      schemaVersion: 4,
      streams: { default: { name: "default", createdAt: new Date(0).toISOString() } },
      current: {},
    }, null, 2) + "\n";
    fs.writeFileSync(path.join(workspaceDir, "streams.json"), streamsBytes, "utf8");

    const unregisteredRepoDir = path.join(workspaceDir, "unregistered-repo");
    const independentGitDir = path.join(rootDir, "independent-gitdir");
    fs.mkdirSync(unregisteredRepoDir, { recursive: true });
    fs.mkdirSync(independentGitDir, { recursive: true });
    fs.writeFileSync(path.join(independentGitDir, "HEAD"), "ref: refs/heads/main\n", "utf8");
    const markerPath = path.join(unregisteredRepoDir, ".git");
    fs.symlinkSync(independentGitDir, markerPath, process.platform === "win32" ? "junction" : "dir");
    const payloadPath = path.join(unregisteredRepoDir, "a.txt");
    fs.writeFileSync(payloadPath, "before payload\n", "utf8");
    assert.equal(fs.existsSync(markerPath), true);

    const ctx = { repoRoot, workspaceDir, wtName, homeDir };
    const first = writeUndoSnapshot(ctx, "evt-linked-marker-1", "before");

    fs.writeFileSync(payloadPath, "changed payload\n", "utf8");
    fs.writeFileSync(path.join(unregisteredRepoDir, "another.txt"), "added payload\n", "utf8");
    const second = writeUndoSnapshot(ctx, "evt-linked-marker-2", "before");

    assert.equal(
      second.stateHash,
      first.stateHash,
      "linked Git-marker payload must not change undo snapshot identity",
    );
    assert.equal(fs.readFileSync(path.join(first.file, "workspace", "streams.json"), "utf8"), streamsBytes);
    assert.equal(fs.readFileSync(path.join(second.file, "workspace", "streams.json"), "utf8"), streamsBytes);
  } finally {
    fs.rmSync(rootDir, { recursive: true, force: true });
  }
});
