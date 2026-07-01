import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";

import { CAPTURE_EXEMPT, CAPTURED_SAMPLES } from "../../fixtures/blackboxCoverage.js";
import { TestRepo } from "../harness.js";

type BlackboxRecord =
  | { type: "begin"; eventId: string; command: string; undo?: { eligible: boolean; reason?: string } }
  | { type: "end"; eventId: string; command?: never; undo?: { eligible: boolean; reason?: string } };

const SEED: Array<[string, string, string]> = [["README.md", "# seeded\n", "seed README"]];
const EXEMPT_SAMPLES: ReadonlyMap<string, readonly string[]> = new Map([
  ["blackbox", ["blackbox", "latest"]],
  ["doctor", ["doctor"]],
  ["help", ["help"]],
  ["schema", ["schema"]],
  ["status", ["status"]],
]);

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

function assertUndoMetadata(record: BlackboxRecord, command: string): void {
  assert.ok(record.undo, `command '${command}' ${record.type} record missing undo metadata`);
  assert.equal(typeof record.undo?.eligible, "boolean", `command '${command}' ${record.type} record should set undo.eligible`);
  if (record.undo?.eligible === false) {
    assert.equal(typeof record.undo.reason, "string", `command '${command}' ${record.type} record should explain non-undoable state`);
    assert.ok(record.undo.reason!.length > 0, `command '${command}' ${record.type} record should include a non-empty undo reason`);
  }
}

function assertCaptured(command: string, records: readonly BlackboxRecord[]): void {
  const begin = records.find((record) => record.type === "begin" && record.command === command);
  assert.ok(begin, `command '${command}' produced no blackbox begin record - is it routed through runCommand?`);
  assertUndoMetadata(begin, command);
  const end = records.find((record) => record.type === "end" && record.eventId === begin.eventId);
  assert.ok(end, `command '${command}' produced no matching blackbox end record - is it routed through runCommand?`);
  assertUndoMetadata(end, command);
}

describe("blackbox command coverage", () => {
  for (const [command, argv] of CAPTURED_SAMPLES) {
    it(`records begin and end for ${command}`, async () => {
      const repo = new TestRepo({ seed: SEED });
      try {
        await repo.runSd([...argv]);
        assertCaptured(command, readBlackboxRecords(repo));
      } finally {
        repo.destroy();
      }
    });
  }

  for (const command of CAPTURE_EXEMPT.keys()) {
    if (command === "update") {
      continue;
    }

    const argv = EXEMPT_SAMPLES.get(command);
    assert.ok(argv, `exempt command '${command}' needs an e2e sample or an explicit skip`);
    it(`does not record exempt command ${command}`, async () => {
      const repo = new TestRepo({ seed: SEED });
      try {
        await repo.runSd([...argv]);
        const recordedCommands = readBlackboxRecords(repo)
          .filter((record) => record.type === "begin")
          .map((record) => record.command);
        assert.equal(
          recordedCommands.includes(command),
          false,
          `exempt command '${command}' produced a blackbox record, so CAPTURE_EXEMPT is stale`,
        );
      } finally {
        repo.destroy();
      }
    });
  }

  it("keeps update exempt without executing self-update", () => {
    // Running self-update would mutate the checkout, so this exemption is verified by accounting only.
    assert.ok(CAPTURE_EXEMPT.has("update"));
  });
});
