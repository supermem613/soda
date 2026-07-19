import path from "node:path";

import { fs } from "../../src/platform/hostFs.js";
import type { TestRepo } from "./harness.js";

export interface UndoHygieneFixture {
  snapshotRoot: string;
  tempPaths: string[];
}

export function seedUndoHygieneFixture(repo: TestRepo): UndoHygieneFixture {
  const workspaceDir = repo.workspaceRepoDir();
  const undoDir = path.join(workspaceDir, "journal", "undo");
  const snapshotRoot = path.join(undoDir, "snapshots");
  const now = Date.now();
  const old = new Date(now - 20 * 60_000);
  const recent = new Date(now - 60_000);

  for (const name of ["reachable-a-before", "reachable-a-after", "reachable-b-before", "reachable-b-after"]) {
    writeSnapshot(snapshotRoot, name, old);
  }
  for (const name of ["orphan-old-a", "orphan-old-b"]) {
    writeSnapshot(snapshotRoot, name, old);
  }
  writeSnapshot(snapshotRoot, "orphan-recent", recent);

  const history = {
    version: 1,
    undo: [
      operation("reachable-a"),
      operation("reachable-b"),
    ],
    redo: [],
  };
  fs.mkdirSync(undoDir, { recursive: true });
  fs.writeFileSync(path.join(undoDir, "history.json"), `${JSON.stringify(history, null, 2)}\n`, "utf8");

  const tempPaths = [
    path.join(undoDir, "history.json.tmp.10.1000"),
    path.join(undoDir, "history.json.tmp.11.1001"),
  ];
  for (const tempPath of tempPaths) {
    fs.writeFileSync(tempPath, "stale-temp", "utf8");
  }
  return { snapshotRoot, tempPaths };
}

export function readUndoHygieneBytes(fixture: UndoHygieneFixture): Record<string, string> {
  const files: Record<string, string> = {};
  const stack = [fixture.snapshotRoot];
  while (stack.length > 0) {
    const current = stack.pop()!;
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      const absolute = path.join(current, entry.name);
      if (entry.isDirectory()) {
        stack.push(absolute);
      } else if (entry.isFile()) {
        files[path.relative(fixture.snapshotRoot, absolute)] = fs.readFileSync(absolute, "utf8");
      }
    }
  }
  for (const tempPath of fixture.tempPaths) {
    files[path.basename(tempPath)] = fs.readFileSync(tempPath, "utf8");
  }
  return files;
}

function writeSnapshot(root: string, name: string, mtime: Date): void {
  const directory = path.join(root, name);
  const payloadPath = path.join(directory, "payload.txt");
  fs.mkdirSync(directory, { recursive: true });
  fs.writeFileSync(payloadPath, name, "utf8");
  fs.writeFileSync(
    path.join(directory, "manifest.json"),
    `${JSON.stringify({ createdAt: mtime.toISOString() })}\n`,
    "utf8",
  );
}

function operation(eventId: string): Record<string, unknown> {
  const ref = (label: string) => ({
    file: "",
    rel: `undo/snapshots/${eventId}-${label}`,
    stateHash: `${eventId}-${label}`,
  });
  return {
    eventId,
    command: "submit",
    argv: [],
    worktree: "main",
    status: "ok",
    recordedAt: "2026-01-01T00:00:00.000Z",
    before: ref("before"),
    after: ref("after"),
  };
}
