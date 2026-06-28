import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { TestRepo } from "../harness.js";

interface Envelope {
  ok: boolean;
  command: string;
  data: {
    record?: BlackboxRecord | null;
    count?: number;
    records?: BlackboxRecord[];
  };
}

interface BlackboxRecord {
  type: "begin" | "end";
  eventId: string;
  ts: string;
  command?: string;
}

function parseEnvelope(stdout: string): Envelope {
  return JSON.parse(stdout) as Envelope;
}

function assertRecordShape(record: BlackboxRecord): void {
  assert.ok(record.type === "begin" || record.type === "end");
  assert.match(record.eventId, /^[0-9a-f-]{36}$/i);
  assert.match(record.ts, /^\d{4}-\d{2}-\d{2}T/);
}

describe("blackbox read verbs", () => {
  it("shows the latest record and recent records from the local command log", async () => {
    const repo = new TestRepo();
    try {
      const recorded = await repo.runSd(["opened"]);
      assert.equal(recorded.status, 0, recorded.stderr || recorded.stdout);

      const latest = await repo.runSd(["blackbox", "latest"]);
      assert.equal(latest.status, 0, latest.stderr || latest.stdout);
      const latestEnvelope = parseEnvelope(latest.stdout);
      assert.equal(latestEnvelope.ok, true);
      assert.equal(latestEnvelope.command, "blackbox");
      assert.ok(latestEnvelope.data.record);
      assertRecordShape(latestEnvelope.data.record);

      const show = await repo.runSd(["blackbox", "show"]);
      assert.equal(show.status, 0, show.stderr || show.stdout);
      const showEnvelope = parseEnvelope(show.stdout);
      assert.equal(showEnvelope.ok, true);
      assert.equal(showEnvelope.command, "blackbox");
      assert.ok(Array.isArray(showEnvelope.data.records));
      assert.ok(showEnvelope.data.records.length > 0);
      assert.equal(showEnvelope.data.count, showEnvelope.data.records.length);
      for (const record of showEnvelope.data.records) {
        assertRecordShape(record);
      }
      assert.ok(showEnvelope.data.records.some((record) => record.type === "begin" && record.command === "opened"));
    } finally {
      repo.destroy();
    }
  });
});
