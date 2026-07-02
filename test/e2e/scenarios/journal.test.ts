import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { fs } from "../../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";

import { TestRepo } from "../harness.js";

interface Envelope {
  ok: boolean;
  command: string;
  data: {
    eventId?: string;
    operation?: JournalOperation | null;
    count?: number;
    operations?: JournalOperation[];
    file?: string;
    entries?: number;
    records?: number;
    segments?: number;
    importedDir?: string;
  };
};

interface JournalOperation {
  eventId: string;
  recordedAt: string;
  command: string;
  worktree?: string | null;
  status?: "ok" | "error" | null;
  recovery?: {
    repoRoot?: string;
    workspaceDir?: string;
    stream?: string;
    sidequest?: string;
    head?: string;
    ref?: string | null;
  };
};

function parseEnvelope(stdout: string): Envelope {
  return JSON.parse(stdout) as Envelope;
}

function assertOperationShape(record: JournalOperation): void {
  assert.match(record.eventId, /^[0-9a-f-]{36}$/i);
  assert.match(record.recordedAt, /^\d{4}-\d{2}-\d{2}T/);
  assert.equal(typeof record.command, "string");
}

describe("journal read verbs", () => {
  it("shows the latest record and recent records from the local command log", async () => {
    const repo = new TestRepo();
    try {
      const recorded = await repo.runSd(["change", "journal-probe"]);
      assert.equal(recorded.status, 0, recorded.stderr || recorded.stdout);

      const show = await repo.runSd(["journal"]);
      assert.equal(show.status, 0, show.stderr || show.stdout);
      const showEnvelope = parseEnvelope(show.stdout);
      assert.equal(showEnvelope.ok, true);
      assert.equal(showEnvelope.command, "journal");
      assert.ok(Array.isArray(showEnvelope.data.operations));
      assert.ok(showEnvelope.data.operations.length > 0);
      assert.equal(showEnvelope.data.count, showEnvelope.data.operations.length);
      for (const record of showEnvelope.data.operations) {
        assertOperationShape(record);
      }
      assert.ok(showEnvelope.data.operations.some((record) => record.command === "change"));
      const begin = showEnvelope.data.operations.find((record) => record.command === "change");
      assert.ok(begin?.recovery?.repoRoot, "begin records include recovery repoRoot");
      assert.ok(begin?.recovery?.workspaceDir, "begin records include recovery workspaceDir");
      assert.equal(begin?.recovery?.stream, "default", "begin records include current stream");

      const detail = await repo.runSd(["journal", begin!.eventId]);
      assert.equal(detail.status, 0, detail.stderr || detail.stdout);
      const detailEnvelope = parseEnvelope(detail.stdout);
      assert.equal(detailEnvelope.command, "journal");
      assert.equal(detailEnvelope.data.operation?.eventId, begin!.eventId);

      const filtered = await repo.runSd(["journal", "--command", "change", "--status", "ok"]);
      assert.equal(filtered.status, 0, filtered.stderr || filtered.stdout);
      const filteredEnvelope = parseEnvelope(filtered.stdout);
      assert.ok(filteredEnvelope.data.operations?.some((record) => record.eventId === begin!.eventId));

      const archive = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "soda-journal-")), "journal.zip");
      const exported = await repo.runSd(["journal", "export", "--output", archive]);
      assert.equal(exported.status, 0, exported.stderr || exported.stdout);
      const exportEnvelope = parseEnvelope(exported.stdout);
      assert.equal(exportEnvelope.data.file, archive);
      assert.ok((exportEnvelope.data.entries ?? 0) > 0, "export wrote at least one entry");
      assert.ok((exportEnvelope.data.records ?? 0) > 0, "export recorded at least one record");

      const imported = await repo.runSd(["journal", "import", "--from", archive]);
      assert.equal(imported.status, 0, imported.stderr || imported.stdout);
      const importEnvelope = parseEnvelope(imported.stdout);
      assert.ok(importEnvelope.data.importedDir, "import reports diagnostic directory");
      assert.ok(fs.existsSync(importEnvelope.data.importedDir!), "import writes diagnostic copy");
    } finally {
      repo.destroy();
    }
  });
});
