import os from "node:os";
import path from "node:path";

import { beginUndoCapture, finishUndoCapture } from "../../src/journal/undo.js";
import { fs } from "../../src/platform/hostFs.js";

export interface UndoCleanupFixture {
  rootDir: string;
  repoRoot: string;
  workspaceDir: string;
  wtName: string;
  homeDir: string;
}

export function createUndoCleanupFixture(): UndoCleanupFixture {
  const rootDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "undo-provisional-cleanup-")));
  const repoRoot = path.join(rootDir, "repo");
  const workspaceDir = path.join(rootDir, "workspace");
  const homeDir = path.join(rootDir, "home");

  fs.mkdirSync(path.join(repoRoot, ".git"), { recursive: true });
  fs.writeFileSync(path.join(repoRoot, ".git", "HEAD"), "ref: refs/heads/main\n", "utf8");
  fs.mkdirSync(workspaceDir, { recursive: true });
  fs.mkdirSync(homeDir, { recursive: true });
  fs.writeFileSync(path.join(workspaceDir, "state.txt"), "before\n", "utf8");

  return { rootDir, repoRoot, workspaceDir, wtName: "main", homeDir };
}

export function seedReachableUndoPair(fixture: UndoCleanupFixture): void {
  const handle = beginUndoCapture(fixture, "submit", [], "seed");
  fs.writeFileSync(path.join(fixture.workspaceDir, "state.txt"), "after\n", "utf8");
  const outcome = finishUndoCapture(fixture, "seed", "submit", [], "main", "ok", handle);
  if (!outcome.eligible) {
    throw new Error(`failed to seed undo pair: ${outcome.reason}`);
  }
}

export function snapshotDirectoryNames(fixture: UndoCleanupFixture): string[] {
  const snapshotRoot = path.join(fixture.workspaceDir, "journal", "undo", "snapshots");
  return fs.readdirSync(snapshotRoot).sort();
}

