import path from "node:path";

import { beginUndoCapture, finishUndoCapture } from "../../src/journal/undo.js";
import { fs } from "../../src/platform/hostFs.js";
import {
  createUndoCleanupFixture,
  snapshotDirectoryNames,
  type UndoCleanupFixture,
} from "./undo-provisional-cleanup-fixture.js";

export interface UndoRetentionFixture extends UndoCleanupFixture {
  statePath: string;
}

export function createUndoRetentionFixture(
  retention: { maxEntries?: number; maxBytes?: number; minEntries?: number } = {},
): UndoRetentionFixture {
  const fixture = createUndoCleanupFixture();
  const statePath = path.join(fixture.workspaceDir, "state.txt");
  fs.writeFileSync(
    path.join(fixture.workspaceDir, "config.json"),
    `${JSON.stringify({
      version: 1,
      journal: {
        undo: {
          maxEntries: String(retention.maxEntries ?? 3),
          maxBytes: String(retention.maxBytes ?? 1024 * 1024),
          minEntries: String(retention.minEntries ?? 1),
        },
      },
    }, null, 2)}\n`,
    "utf8",
  );
  return { ...fixture, statePath };
}

export function captureChanges(fixture: UndoRetentionFixture, count: number): void {
  for (let index = 1; index <= count; index += 1) {
    const eventId = `capture-${index}`;
    const handle = beginUndoCapture(fixture, "submit", [], eventId);
    fs.writeFileSync(fixture.statePath, `state-${index}\n`, "utf8");
    const outcome = finishUndoCapture(fixture, eventId, "submit", [], "main", "ok", handle);
    if (!outcome.eligible) {
      throw new Error(`failed to record ${eventId}: ${outcome.reason}`);
    }
  }
}

export function snapshotNames(fixture: UndoRetentionFixture): string[] {
  return snapshotDirectoryNames(fixture);
}
