import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { TestRepo } from "../harness.js";

interface Envelope {
  ok: boolean;
  command: string;
  data: {
    record?: BlackboxRecord | null;
    count?: number;
    records?: BlackboxRecord[];
    file?: string;
    segments?: number;
    importedDir?: string;
  };
};

interface BlackboxRecord {
  type: "begin" | "end";
  eventId: string;
  ts: string;
  command?: string;
  worktree?: string | null;
  recovery?: {
    repoRoot?: string;
    workspaceDir?: string;
    stream?: string;
    sidequest?: string;
    head?: string;
    ref?: string | null;
  };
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
      const begin = showEnvelope.data.records.find((record) => record.type === "begin" && record.command === "opened");
      assert.ok(begin?.recovery?.repoRoot, "begin records include recovery repoRoot");
      assert.ok(begin?.recovery?.workspaceDir, "begin records include recovery workspaceDir");
      assert.equal(begin?.recovery?.stream, "default", "begin records include current stream");

      const query = await repo.runSd(["blackbox", "query", "--command", "opened", "--worktree", begin!.worktree ?? ""]);
      assert.equal(query.status, 0, query.stderr || query.stdout);
      const queryEnvelope = parseEnvelope(query.stdout);
      assert.ok(queryEnvelope.data.records?.some((record) => record.eventId === begin!.eventId));
      assert.ok(queryEnvelope.data.records?.every((record) => record.eventId === begin!.eventId));

      const archive = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "soda-blackbox-")), "blackbox.zip");
      const exported = await repo.runSd(["blackbox", "export", "--output", archive]);
      assert.equal(exported.status, 0, exported.stderr || exported.stdout);
      const exportEnvelope = parseEnvelope(exported.stdout);
      assert.equal(exportEnvelope.data.file, archive);
      assert.ok((exportEnvelope.data.segments ?? 0) > 0, "export wrote at least one segment");

      const imported = await repo.runSd(["blackbox", "import", "--from", archive]);
      assert.equal(imported.status, 0, imported.stderr || imported.stdout);
      const importEnvelope = parseEnvelope(imported.stdout);
      assert.ok(importEnvelope.data.importedDir, "import reports diagnostic directory");
      assert.ok(fs.existsSync(importEnvelope.data.importedDir!), "import writes diagnostic copy");
    } finally {
      repo.destroy();
    }
  });
});
