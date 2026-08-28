import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import {
  createReviewSession,
  readReviewSessionStructure,
  writeReviewSessionStructure,
} from "../../src/review/sessionStore.js";
import {
  buildReviewSessionStructure,
  filterReviewStructureFiles,
} from "../../src/review/sessionStructure.js";
import type { VdiffRecord } from "../../src/review/records.js";
import { removeTempDir } from "../support/temp.js";

function makeWorkspace(): string {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-review-structure-"));
  fs.mkdirSync(path.join(root, ".sd"), { recursive: true });
  return root;
}

test("buildReviewSessionStructure is structure-first from file records", () => {
  // SAFETY: fixture records match VdiffRecord.
  const records = [
    {
      kind: "file",
      path: "src/a.ts",
      cl: "default",
      action: "edit",
      additions: 2,
      deletions: 1,
    },
    {
      kind: "file",
      path: "src/b.ts",
      cl: "default",
      action: "add",
      additions: 4,
      deletions: 0,
    },
  ] as VdiffRecord[];

  const structure = buildReviewSessionStructure({
    sessionId: "s1",
    records,
    generatedAt: "2026-08-14T02:00:00.000Z",
  });
  assert.equal(structure.schemaVersion, 1);
  assert.equal(structure.files.length, 2);
  assert.equal(structure.files[0]?.path, "src/a.ts");
  assert.equal(structure.files[0]?.additions, 2);
  assert.equal(structure.files[1]?.path, "src/b.ts");
  assert.equal(
    filterReviewStructureFiles(structure, "src/b.ts").map((f) => f.path).join(","),
    "src/b.ts",
  );
});

test("write/read structure persists under the session artifact", () => {
  const repoRoot = makeWorkspace();
  const workspaceDir = path.join(repoRoot, ".sd");
  try {
    createReviewSession({
      workspaceDir,
      repoRoot,
      sessionId: "s-struct",
      surface: "vdiff",
      cwd: repoRoot,
    });
    const structure = buildReviewSessionStructure({
      sessionId: "s-struct",
      records: [
        // SAFETY: fixture record matches VdiffRecord.
        {
          kind: "file",
          path: "README.md",
          cl: "default",
          action: "edit",
          additions: 1,
          deletions: 0,
        } as VdiffRecord,
      ],
      generatedAt: "2026-08-14T02:01:00.000Z",
    });
    writeReviewSessionStructure(workspaceDir, "s-struct", structure);
    const loaded = readReviewSessionStructure(workspaceDir, "s-struct");
    assert.ok(loaded);
    assert.equal(loaded.files.length, 1);
    assert.equal(loaded.files[0]?.path, "README.md");
    assert.ok(fs.existsSync(path.join(workspaceDir, "review", "sessions", "s-struct", "structure.json")));
  } finally {
    removeTempDir(repoRoot);
  }
});
