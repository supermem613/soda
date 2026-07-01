import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";

import { TestRepo } from "../harness.js";

type BlackboxRecord =
  | { type: "begin"; eventId: string; command: string; undo?: { eligible: boolean; reason?: string } }
  | { type: "end"; eventId: string; undo?: { eligible: boolean; reason?: string } };

function readBlackboxRecords(repo: TestRepo): BlackboxRecord[] {
  let dir: string;
  try {
    dir = path.join(repo.workspaceRepoDir(), "blackbox");
  } catch {
    return [];
  }
  try {
    return fs
      .readdirSync(dir)
      .filter((name) => name.endsWith(".ndjson"))
      .sort()
      .flatMap((name) =>
        fs
          .readFileSync(path.join(dir, name), "utf8")
          .split(/\r?\n/)
          .filter(Boolean)
          .flatMap((line): BlackboxRecord[] => {
            try {
              const parsed = JSON.parse(line) as BlackboxRecord;
              return parsed.type === "begin" || parsed.type === "end" ? [parsed] : [];
            } catch {
              return [];
            }
          }),
      );
  } catch {
    return [];
  }
}

function assertUndoMeta(record: BlackboxRecord, command: string): void {
  assert.ok(record.undo, `${command} ${record.type} record missing undo metadata`);
  assert.equal(typeof record.undo?.eligible, "boolean", `${command} ${record.type} record should set undo.eligible`);
  if (record.undo?.eligible === false) {
    assert.equal(typeof record.undo.reason, "string", `${command} ${record.type} record should explain non-undoable state`);
    assert.ok(record.undo.reason!.length > 0, `${command} ${record.type} record should include a non-empty undo reason`);
  }
}

describe("undo runtime guards", () => {
  it("warns when undo snapshot capture fails and records forensic undo metadata", async () => {
    const repo = new TestRepo({ seed: [["README.md", "# seeded\n", "seed README"]] });
    try {
      const init = await repo.runSd(["init", "undo-guard-sample"]);
      assert.equal(init.status, 0, `init should succeed; stderr: ${init.stderr}`);

      fs.writeFileSync(path.join(repo.cwd, ".sd", "undo"), "blocked", "utf8");

      const result = await repo.runSd(["opened"]);
      assert.equal(result.status, 0, `opened should still succeed; stderr: ${result.stderr}`);
      assert.match(result.stderr, /undo/i, "expected warning to mention undo");
      assert.match(result.stderr, /(capture|forensic|evidence)/i, "expected warning to mention undo capture or forensic evidence");
      assert.match(result.stderr, /(eventid|event id|command)/i, "expected warning to mention an eventId or command");

      const records = readBlackboxRecords(repo);
      const begin = records.find((record) => record.type === "begin" && record.command === "opened");
      assert.ok(begin, "opened command should create a blackbox begin record");
      assertUndoMeta(begin, "opened");
      const end = records.find((record) => record.type === "end" && record.eventId === begin.eventId);
      assert.ok(end, "opened command should create a matching blackbox end record");
      assertUndoMeta(end, "opened");
    } finally {
      repo.destroy();
    }
  });
});
