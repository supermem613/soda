import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

import { TestRepo } from "./harness.js";
import { makeCaptureHost } from "../../src/platform/host.js";
import { beginJournalCapture, writeJournalEnd } from "../../src/runtime.js";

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
  lifecycleHooks?: Array<{
    hook: string;
    ran: boolean;
    exitCode: number;
    durationMs?: number;
    skipped?: string;
  }>;
};

function parseEnvelope(stdout: string): Envelope {
  return /* SAFETY: asserted as Envelope. */ JSON.parse(stdout) as Envelope;
}

function assertOperationRecord(record: JournalOperation): void {
  assert.match(record.eventId, /^[0-9a-f-]{36}$/i);
  assert.match(record.recordedAt, /^\d{4}-\d{2}-\d{2}T/);
  assert.equal(runtimeTypeName(record.command), "string");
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
        assertOperationRecord(record);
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

      const filtered = await repo.runSd(["journal", "-c", "change", "-t", "ok"]);
      assert.equal(filtered.status, 0, filtered.stderr || filtered.stdout);
      const filteredEnvelope = parseEnvelope(filtered.stdout);
      assert.ok(filteredEnvelope.data.operations?.some((record) => record.eventId === begin!.eventId));

      const archive = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "soda-journal-")), "journal.zip");
      const exported = await repo.runSd(["journal", "export", "-o", archive]);
      assert.equal(exported.status, 0, exported.stderr || exported.stdout);
      const exportEnvelope = parseEnvelope(exported.stdout);
      assert.equal(exportEnvelope.data.file, archive);
      assert.ok((exportEnvelope.data.entries ?? 0) > 0, "export wrote at least one entry");
      assert.ok((exportEnvelope.data.records ?? 0) > 0, "export recorded at least one record");

      const imported = await repo.runSd(["journal", "import", "-i", archive]);
      assert.equal(imported.status, 0, imported.stderr || imported.stdout);
      const importEnvelope = parseEnvelope(imported.stdout);
      assert.ok(importEnvelope.data.importedDir, "import reports diagnostic directory");
      assert.ok(fs.existsSync(importEnvelope.data.importedDir!), "import writes diagnostic copy");
    } finally {
      repo.destroy();
    }
  });


  it("projects seeded lifecycleHooks on list and event detail", async () => {
    const repo = new TestRepo();
    try {
      const bootstrap = await repo.runSd(["change", "journal-hooks-seed"]);
      assert.equal(bootstrap.status, 0, bootstrap.stderr || bootstrap.stdout);

      const captureHost = makeCaptureHost({ homeDir: repo.home });
      const capture = beginJournalCapture(
        "pull",
        { workingDir: repo.cwd, host: captureHost.host },
        { force: true },
      );
      assert.ok(capture, "journal capture started for pull lifecycleHooks seed");

      writeJournalEnd(capture, {
        status: "ok",
        exitCode: 0,
        lifecycleHooks: [
          {
            hook: "post-merge",
            ran: true,
            exitCode: 0,
            durationMs: 1,
          },
        ],
      }, captureHost.host);

      const list = await repo.runSd(["journal", "-c", "pull", "-m", "1"]);
      assert.equal(list.status, 0, list.stderr || list.stdout);
      const listEnvelope = parseEnvelope(list.stdout);
      assert.equal(listEnvelope.ok, true);
      assert.equal(listEnvelope.data.operations?.length, 1, "list returns the seeded pull end");
      const listed = /* SAFETY: asserted as JournalOperation & { lifecycleHooks?: Array<{ hook: string; ran: boolean; exitCode: number }>; }. */ listEnvelope.data.operations![0] as JournalOperation & {
        lifecycleHooks?: Array<{ hook: string; ran: boolean; exitCode: number }>;
      };
      assert.ok(Array.isArray(listed.lifecycleHooks), "list projects lifecycleHooks");
      assert.equal(listed.lifecycleHooks!.length, 1);
      assert.equal(listed.lifecycleHooks![0].hook, "post-merge");
      assert.equal(listed.lifecycleHooks![0].ran, true);
      assert.equal(listed.lifecycleHooks![0].exitCode, 0);

      const detail = await repo.runSd(["journal", listed.eventId]);
      assert.equal(detail.status, 0, detail.stderr || detail.stdout);
      const detailEnvelope = parseEnvelope(detail.stdout);
      const operation = /* SAFETY: asserted as JournalOperation & { lifecycleHooks?: Array<{ hook: string; ran: boolean; exitCode: number }>; } | null | undefined. */ detailEnvelope.data.operation as JournalOperation & {
        lifecycleHooks?: Array<{ hook: string; ran: boolean; exitCode: number }>;
      } | null | undefined;
      assert.ok(operation, "detail returns the seeded operation");
      assert.ok(Array.isArray(operation!.lifecycleHooks), "detail projects lifecycleHooks");
      assert.equal(operation!.lifecycleHooks!.length, 1);
      assert.equal(operation!.lifecycleHooks![0].hook, "post-merge");
      assert.equal(operation!.lifecycleHooks![0].ran, true);
      assert.equal(operation!.lifecycleHooks![0].exitCode, 0);
    } finally {
      repo.destroy();
    }
  });
  it("reports end-state recovery after an erroring command moves HEAD", async () => {
    const repo = new TestRepo({ seed: [["base.txt", "base\n", "base"]] });
    try {
      const bootstrap = await repo.runSd(["change", "journal-bootstrap"]);
      assert.equal(bootstrap.status, 0, bootstrap.stderr || bootstrap.stdout);

      const beforeHead = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const captureHost = makeCaptureHost({ homeDir: repo.home });
      const capture = beginJournalCapture(
        "submit",
        { workingDir: repo.cwd, host: captureHost.host },
        { force: true },
      );
      assert.ok(capture, "journal capture started");

      const afterHead = repo.externalCommit("later.txt", "later\n", "later");
      assert.notEqual(afterHead, beforeHead);

      writeJournalEnd(capture, {
        status: "error",
        exitCode: 1,
        errorMessage: "soda: synthetic failure after HEAD moved.",
      }, captureHost.host);

      const detail = await repo.runSd(["journal", capture.eventId]);
      assert.equal(detail.status, 0, detail.stderr || detail.stdout);
      const detailEnvelope = parseEnvelope(detail.stdout);
      assert.equal(detailEnvelope.data.operation?.recovery?.head, afterHead);
    } finally {
      repo.destroy();
    }
  });
});
