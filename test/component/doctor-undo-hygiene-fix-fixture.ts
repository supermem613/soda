import path from "node:path";

import { fs } from "../../src/platform/hostFs.js";
import {
  seedUndoHygieneFixture,
  type UndoHygieneFixture,
} from "./doctor-undo-hygiene-report-fixture.js";
import type { TestRepo } from "./harness.js";

export interface UndoHygieneFixFixture extends UndoHygieneFixture {
  oldOrphanPaths: string[];
  recentOrphanPath: string;
  reachablePaths: string[];
}

export function seedUndoHygieneFixFixture(repo: TestRepo): UndoHygieneFixFixture {
  const fixture = seedUndoHygieneFixture(repo);
  return {
    ...fixture,
    oldOrphanPaths: [
      path.join(fixture.snapshotRoot, "orphan-old-a"),
      path.join(fixture.snapshotRoot, "orphan-old-b"),
    ],
    recentOrphanPath: path.join(fixture.snapshotRoot, "orphan-recent"),
    reachablePaths: [
      path.join(fixture.snapshotRoot, "reachable-a-before"),
      path.join(fixture.snapshotRoot, "reachable-a-after"),
      path.join(fixture.snapshotRoot, "reachable-b-before"),
      path.join(fixture.snapshotRoot, "reachable-b-after"),
    ],
  };
}

export function allExist(paths: string[]): boolean {
  return paths.every((candidate) => fs.existsSync(candidate));
}

export function noneExist(paths: string[]): boolean {
  return paths.every((candidate) => !fs.existsSync(candidate));
}
