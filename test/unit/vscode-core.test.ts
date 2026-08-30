import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { SCHEMA_VERSION } from "../../src/formatters/index.js";
import {
  VSCODE_CORE_SCHEMA_VERSION,
  chunkSpec,
  findChunkAt,
  formatBinarySummary,
  groupChangelists,
  isChunkDiffRecord,
  isFileDiffRecord,
  isMaterializedFileRecord,
  isSchemaSummary,
  isSodaIneligibleWorkspaceError,
  parseSdEnvelope,
  sodaActionDecoration,
  type FileDiffRecord,
  type MaterializedFileRecord,
} from "../../src/vscodeCore/index.js";

const editRecord: FileDiffRecord = {
  kind: "file",
  path: "src/app.ts",
  action: "edit",
  cl: "feature",
  oldPath: "src/app.ts",
  newPath: "src/app.ts",
  format: "unified",
  additions: 2,
  deletions: 1,
  diff: "@@ -1 +1 @@\n-old\n+new",
};

describe("vscode core", () => {
  it("pins its schema version to the soda formatter source of truth", () => {
    assert.equal(VSCODE_CORE_SCHEMA_VERSION, SCHEMA_VERSION);
    assert.equal(isSchemaSummary({
      schemaVersion: SCHEMA_VERSION,
      cliVersion: "0.21.1",
      commandPaths: [["schema"], ["diff"], ["materialize"]],
    }), true);
  });

  it("parses current soda JSON envelopes", () => {
    const success = parseSdEnvelope(JSON.stringify({
      ok: true,
      command: "diff",
      schemaVersion: SCHEMA_VERSION,
      timingMs: 12,
      data: [editRecord],
    }));
    assert.equal(success.ok, true);
    assert.equal(success.schemaVersion, SCHEMA_VERSION);
    assert.deepEqual(success.data, [editRecord]);

    const error = parseSdEnvelope(JSON.stringify({
      ok: false,
      command: "diff",
      schemaVersion: SCHEMA_VERSION,
      timingMs: 9,
      error: "soda: missing.txt is not opened",
      hint: "Run sd open first.",
    }));
    assert.equal(error.ok, false);
    assert.equal(error.hint, "Run sd open first.");
  });

  it("validates diff and materialized records from sd data", () => {
    assert.equal(isFileDiffRecord(editRecord), true);
    assert.equal(isChunkDiffRecord({
      kind: "chunk",
      path: "src/app.ts",
      index: 0,
      worktreeStart: 10,
      worktreeLines: 3,
      headStart: 10,
      headLines: 2,
      cl: "feature",
    }), true);
    assert.equal(isMaterializedFileRecord({
      path: "src/app.ts",
      cl: "feature",
      action: "edit",
      type: "text",
      binary: false,
      schemaVersion: SCHEMA_VERSION,
      base: "old\n",
      post: "new\n",
    }), true);
  });

  it("projects changelist groups and action decoration as pure data", () => {
    const groups = groupChangelists([
      editRecord,
      { ...editRecord, path: "README.md", cl: undefined },
    ], ["empty"]);

    assert.deepEqual(groups.map((group) => [group.cl, group.files.map((file) => file.path)]), [
      ["default", ["README.md"]],
      ["empty", []],
      ["feature", ["src/app.ts"]],
    ]);
    assert.deepEqual(sodaActionDecoration("delete"), {
      label: "remove",
      icon: "diff-removed",
      color: "gitDecoration.deletedResourceForeground",
      strikeThrough: true,
    });
  });

  it("formats binary summaries and selects current chunk specs", () => {
    const materialized: MaterializedFileRecord = {
      path: "logo.png",
      cl: "assets",
      action: "edit",
      type: "binary",
      binary: true,
      schemaVersion: SCHEMA_VERSION,
      base: null,
      post: null,
      baseSize: 10,
      postSize: 12,
      baseSha: "before",
      postSha: "after",
    };
    assert.match(formatBinarySummary("logo.png", materialized), /SHA-1: before/);

    const chunk = findChunkAt([{
      kind: "chunk",
      path: "src/app.ts",
      index: 0,
      worktreeStart: 10,
      worktreeLines: 3,
      headStart: 10,
      headLines: 2,
      cl: "feature",
    }], "src/app.ts", 11);
    assert.ok(chunk);
    assert.equal(chunkSpec("src/app.ts", chunk), "src/app.ts:10-12");
  });

  it("classifies missing git and soda workspaces as ineligible", () => {
    assert.equal(
      isSodaIneligibleWorkspaceError(
        "c:\\Users\\marcusm\\.copilot - not in a git repository.\nRun sd from inside a git repository (or one of its subdirectories).",
      ),
      true,
    );
    assert.equal(
      isSodaIneligibleWorkspaceError("C:/src/app - not a soda workspace."),
      true,
    );
    assert.equal(
      isSodaIneligibleWorkspaceError("soda: missing.txt is not opened"),
      false,
    );
  });
});
