import { strict as assert } from "node:assert";
import path from "node:path";
import { describe, it } from "node:test";

import { fs } from "../../src/platform/hostFs.js";
import { TestRepo } from "./harness.js";

type JournalRecord =
  | { type: "begin"; eventId: string; command: string; undo?: { eligible: boolean; reason?: string } }
  | { type: "end"; eventId: string; undo?: { eligible: boolean; reason?: string } };

type SuccessEnvelope = {
  ok: boolean;
  command: string;
  schemaVersion: number;
  timingMs: number;
  data: unknown;
  meta?: { undoCaptureGap?: { command: string; eventId: string; reason: string } };
};

function readJournalRecords(repo: TestRepo): JournalRecord[] {
  const dir = path.join(repo.workspaceRepoDir(), "journal");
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
          const parsed = /* SAFETY: asserted as JournalRecord. */ JSON.parse(line) as JournalRecord;
          return parsed.type === "begin" || parsed.type === "end" ? [parsed] : [];
        }),
    );
}

type BeginRecordForResultContract = { eventId: string; reason: string; eligible: boolean };
function beginRecordFor(repo: TestRepo, command: string): BeginRecordForResultContract {
  const begins = readJournalRecords(repo).filter((r): r is Extract<JournalRecord, { type: "begin" }> => r.type === "begin" && r.command === command);
  const begin = begins[begins.length - 1];
  assert.ok(begin, `expected a journal begin record for ${command}`);
  return { eventId: begin.eventId, reason: begin.undo?.reason ?? "", eligible: begin.undo?.eligible ?? false };
}

/**
 * Occupy the snapshot root with a regular file. The capture path creates its
 * per-event directory beneath this path, so the create fails and the command
 * proceeds with no undo record. This is a durable capture failure rather than a
 * transient one, which is what separates a reportable gap from contention that
 * merely needs waiting out.
 */
function blockSnapshotRoot(repo: TestRepo): void {
  const snapshots = path.join(repo.workspaceRepoDir(), "journal", "undo", "snapshots");
  fs.rmSync(snapshots, { recursive: true, force: true });
  fs.mkdirSync(path.dirname(snapshots), { recursive: true });
  fs.writeFileSync(snapshots, "occupied\n", "utf8");
}

function sortedKeys(envelope: SuccessEnvelope): string[] {
  return Object.keys(envelope).sort();
}

const BASE_ENVELOPE_KEYS = ["command", "data", "ok", "schemaVersion", "timingMs"];

describe("undo capture gap envelope contract", () => {
  it("a durable undo capture failure is reported as meta.undoCaptureGap in the success envelope", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    try {
      fs.writeFileSync(path.join(repo.cwd, "conf.txt"), "first\n", "utf8");
      assert.equal((await repo.runSd(["revert", "conf.txt"])).status, 0, "the first revert establishes the workspace layout");

      fs.writeFileSync(path.join(repo.cwd, "conf.txt"), "modified\n", "utf8");
      blockSnapshotRoot(repo);

      const result = await repo.runSd(["revert", "conf.txt"]);
      assert.equal(result.status, 0, `revert should still succeed: ${result.stderr || result.stdout}`);

      const envelope = /* SAFETY: asserted as SuccessEnvelope. */ JSON.parse(result.stdout) as SuccessEnvelope;
      assert.equal(envelope.ok, true, "the command reports success");

      const begin = beginRecordFor(repo, "revert");
      assert.equal(begin.eligible, false, "the journal records the capture as ineligible");
      assert.deepEqual(
        envelope.meta?.undoCaptureGap,
        { command: "revert", eventId: begin.eventId, reason: begin.reason },
        "the success envelope carries the capture gap that the journal recorded",
      );
    } finally {
      repo.destroy();
    }
  });

  it("a suppressed capture reason leaves the success envelope at its base key set", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    try {
      const result = await repo.runSd(["opened"]);
      assert.equal(result.status, 0, `opened should succeed: ${result.stderr || result.stdout}`);

      const envelope = /* SAFETY: asserted as SuccessEnvelope. */ JSON.parse(result.stdout) as SuccessEnvelope;
      assert.equal(envelope.ok, true, "the command reports success");
      assert.deepEqual(sortedKeys(envelope), BASE_ENVELOPE_KEYS, "a suppressed reason adds no envelope key");
    } finally {
      repo.destroy();
    }
  });

  it("sidequest list does not report designed non-undoability as an undo capture gap", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    try {
      const result = await repo.runSd(["sidequest", "list"]);
      assert.equal(result.status, 0, `sidequest list should succeed: ${result.stderr || result.stdout}`);
      assert.equal(
        result.stderr.includes("undo forensic evidence"),
        false,
        `sidequest list must not warn on designed non-undoability: ${result.stderr}`,
      );

      const envelope = /* SAFETY: asserted as SuccessEnvelope. */ JSON.parse(result.stdout) as SuccessEnvelope;
      assert.equal(envelope.ok, true, "the command reports success");
      assert.deepEqual(sortedKeys(envelope), BASE_ENVELOPE_KEYS, "designed sidequest non-undoability adds no envelope key");
    } finally {
      repo.destroy();
    }
  });

  it("an eligible capture leaves the success envelope at its base key set", async () => {
    const repo = new TestRepo({ seed: [["conf.txt", "base\n", "c1"]] });
    try {
      fs.writeFileSync(path.join(repo.cwd, "conf.txt"), "modified\n", "utf8");

      const result = await repo.runSd(["revert", "conf.txt"]);
      assert.equal(result.status, 0, `revert should succeed: ${result.stderr || result.stdout}`);

      const envelope = /* SAFETY: asserted as SuccessEnvelope. */ JSON.parse(result.stdout) as SuccessEnvelope;
      assert.deepEqual(sortedKeys(envelope), BASE_ENVELOPE_KEYS, "a successful capture adds no envelope key");
      assert.equal(beginRecordFor(repo, "revert").eligible, true, "the journal records the capture as eligible");
    } finally {
      repo.destroy();
    }
  });
});
