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

  fs.mkdirSync(repoRoot, { recursive: true });
  fs.mkdirSync(homeDir, { recursive: true });
  fs.mkdirSync(path.join(repoRoot, ".git"), { recursive: true });
  fs.writeFileSync(path.join(repoRoot, ".git", "HEAD"), "ref: refs/heads/main\n", "utf8");

  return { rootDir, repoRoot, workspaceDir: repoRoot, wtName: "main", homeDir };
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
