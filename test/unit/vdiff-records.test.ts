import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import assert from "node:assert/strict";
import { test } from "node:test";
import type { JsonObject } from "../../src/domain/json.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

import { buildMergeRecords } from "../../src/vdiff/mergeRecords.js";
import { classifyVdiffRecord, type NormalizedVdiffRecord } from "../../src/review/records.js";

type JsonRecord = JsonObject;

interface Capture {
  data: JsonRecord[];
}

function readCapture(filePath: string): Capture {
  return /* SAFETY: asserted as Capture. */ JSON.parse(readFileSync(filePath, "utf8")) as Capture;
}

function stringField(record: JsonRecord, field: string): string {
  const value = record[field];
  if (!isRuntimeString(value)) {
    throw new Error(`capture field ${field} must be a string`);
  }
  return value;
}

test("vdiff records union > classifies every recorded golden record to the kind the artifact carries", () => {
  const manifestRecord = {
    kind: "file",
    path: "manifest.txt",
    action: "edit",
    cl: "default",
    type: "text",
  } satisfies NormalizedVdiffRecord;
  assert.strictEqual(classifyVdiffRecord(manifestRecord), "file");

  const diffCapture = readCapture("test/fixtures/shared-core/diff-one.capture.json");
  for (const entry of diffCapture.data) {
    assert.strictEqual(classifyVdiffRecord(entry), entry.kind);
  }

  const conflictsCapture = readCapture("test/fixtures/shared-core/conflicts-chunks.capture.json");
  const conflictEntry = conflictsCapture.data[0];
  assert.ok(conflictEntry);

  const tempRoot = mkdtempSync(path.join(tmpdir(), "vdiff-records-"));
  const repoRoot = path.join(tempRoot, "repo");
  const workspaceDir = path.join(tempRoot, "workspace");
  const wtName = "capture";
  const conflictsPath = path.join(workspaceDir, "worktrees", wtName, "conflicts.json");
  mkdirSync(repoRoot, { recursive: true });
  mkdirSync(path.dirname(conflictsPath), { recursive: true });
  writeFileSync(
    conflictsPath,
    JSON.stringify({
      version: 3,
      conflicts: [
        {
          path: stringField(conflictEntry, "path"),
          cls: Array.isArray(conflictEntry.cls) ? conflictEntry.cls : [],
          currentRef: conflictEntry.currentRef ?? null,
          otherRef: conflictEntry.otherRef ?? null,
          base: stringField(conflictEntry, "base"),
          ours: stringField(conflictEntry, "ours"),
          theirs: stringField(conflictEntry, "theirs"),
          decisions: {},
        },
      ],
    }),
    "utf8",
  );

  try {
    const mergeRecords = buildMergeRecords(/* SAFETY: asserted as Parameters<typeof buildMergeRecords>[0]. */ {
      repoRoot,
      workspaceDir,
      wtName,
    } as Parameters<typeof buildMergeRecords>[0]);
    const mergeRecord = mergeRecords.find((record) => record.kind === "merge");
    const mergeChunkRecord = mergeRecords.find((record) => record.kind === "mergeChunk");
    assert.ok(mergeRecord);
    assert.ok(mergeChunkRecord);
    assert.strictEqual(classifyVdiffRecord(mergeRecord), mergeRecord.kind);
    assert.strictEqual(classifyVdiffRecord(mergeChunkRecord), mergeChunkRecord.kind);
  } finally {
    rmSync(tempRoot, { recursive: true, force: true });
  }

  assert.strictEqual(classifyVdiffRecord({ kind: "nope" }), undefined);
  assert.strictEqual(classifyVdiffRecord(null), undefined);
});
