import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { describe, it } from "node:test";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

import { CAPTURE_EXEMPT, CAPTURED_SAMPLES } from "../fixtures/journalCoverage.js";
import { TestRepo } from "./harness.js";

type JournalRecord =
  | { type: "begin"; eventId: string; command: string; undo?: { eligible: boolean; reason?: string } }
  | { type: "end"; eventId: string; command?: never; undo?: { eligible: boolean; reason?: string } };

const SEED: Array<[string, string, string]> = [["README.md", "# seeded\n", "seed README"]];
const EXEMPT_SAMPLES: ReadonlyMap<string, readonly string[]> = new Map([
  ["doctor", ["doctor"]],
  ["diff", ["diff"]],
  ["help", ["help"]],
  ["journal", ["journal"]],
  ["opened", ["opened"]],
  ["review", ["review"]],
  ["schema", ["schema"]],
  ["status", ["status"]],
  ["uninit", ["uninit"]],
  ["dev", ["dev", "git-interlock", "status"]],
]);

function readJournalRecords(repo: TestRepo): JournalRecord[] {
  const dirs = new Set<string>([path.join(repo.home, ".sd", "journal")]);
  try {
    dirs.add(path.join(repo.workspaceRepoDir(), "journal"));
  } catch {
    // Establishing verbs can record before a repo workspace exists.
  }
  return [...dirs].flatMap((dir) => {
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
            .flatMap((line): JournalRecord[] => {
              try {
                const parsed = /* SAFETY: asserted as JournalRecord. */ JSON.parse(line) as JournalRecord;
                return parsed.type === "begin" || parsed.type === "end" ? [parsed] : [];
              } catch {
                return [];
              }
            }),
        );
    } catch {
      return [];
    }
  });
}

function assertUndoMetadata(record: JournalRecord, command: string): void {
  assert.ok(record.undo, `command '${command}' ${record.type} record missing undo metadata`);
  assert.equal(runtimeTypeName(record.undo?.eligible), "boolean", `command '${command}' ${record.type} record should set undo.eligible`);
  if (record.undo?.eligible === false) {
    assert.equal(runtimeTypeName(record.undo.reason), "string", `command '${command}' ${record.type} record should explain non-undoable state`);
    assert.ok(record.undo.reason!.length > 0, `command '${command}' ${record.type} record should include a non-empty undo reason`);
  }
}

function assertCaptured(command: string, records: readonly JournalRecord[]): void {
  const begin = records.find((record) => record.type === "begin" && record.command === command);
  assert.ok(begin, `command '${command}' produced no journal begin record - is it routed through runCommand?`);
  assertUndoMetadata(begin, command);
  const end = records.find((record) => record.type === "end" && record.eventId === begin.eventId);
  assert.ok(end, `command '${command}' produced no matching journal end record - is it routed through runCommand?`);
  assertUndoMetadata(end, command);
}

describe("journal command coverage", () => {
  for (const [command, argv] of CAPTURED_SAMPLES) {
    it(`records begin and end for ${command}`, async () => {
      const repo = new TestRepo({ seed: SEED });
      try {
        await repo.runSd([...argv]);
        assertCaptured(command, readJournalRecords(repo));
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
    assert.ok(argv, `exempt command '${command}' needs a component sample or an explicit skip`);
    it(`does not record exempt command ${command}`, async () => {
      const repo = new TestRepo({ seed: SEED });
      try {
        await repo.runSd([...argv]);
        const recordedCommands = readJournalRecords(repo)
          .filter((record) => record.type === "begin")
          .map((record) => record.command);
        assert.equal(
          recordedCommands.includes(command),
          false,
          `exempt command '${command}' produced a journal record, so CAPTURE_EXEMPT is stale`,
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
