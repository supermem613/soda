import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { describe, it } from "node:test";

import { makeCaptureHost } from "../../src/platform/host.js";
import { maybeWriteJournalSentinel } from "../../src/runtime.js";
import { TestRepo } from "./harness.js";

function readJournalRecords(repo: TestRepo): Array<{ type: string; command?: string; eventId?: string }> {
  const sinkDir = repo.journalSinkDir();
  if (!fs.existsSync(sinkDir)) {
    return [];
  }
  return fs
    .readdirSync(sinkDir)
    .filter((name) => name.endsWith(".ndjson"))
    .flatMap((name) =>
      fs
        .readFileSync(path.join(sinkDir, name), "utf8")
        .split(/\r?\n/)
        .filter(Boolean)
        .map((line) => /* SAFETY: asserted as journal record. */ JSON.parse(line) as { type: string; command?: string; eventId?: string }),
    );
}

describe("journal sentinel fallback", () => {
  it("config list through CLI records begin/end without a missing-begin sentinel warning", async () => {
    const repo = new TestRepo();
    try {
      const result = await repo.runSd(["config", "list"]);
      assert.equal(result.status, 0, result.stderr || result.stdout);
      assert.equal(result.stderr, "", `expected empty stderr on captured config list, got: ${result.stderr}`);

      const records = readJournalRecords(repo);
      const begin = records.find((record) => record.type === "begin" && record.command === "config");
      assert.ok(begin, "config list produced no journal begin record");
      const end = records.find((record) => record.type === "end" && record.eventId === begin.eventId);
      assert.ok(end, "config list produced no matching journal end record");
      assert.deepEqual(
        records.map((record) => record.type).sort(),
        ["begin", "end"],
        `expected only begin/end journal records for captured config list, got: ${JSON.stringify(records)}`,
      );
    } finally {
      repo.destroy();
    }
  });

  it("warns and leaves a fallback forensic record when a non-exempt command finishes without journalEventId", () => {
    const repo = new TestRepo();
    try {
      const cap = makeCaptureHost({ homeDir: repo.home });
      maybeWriteJournalSentinel("repair", { workingDir: repo.cwd, host: cap.host }, cap.host);

      assert.match(cap.stderr(), /missing journal begin|sentinel forensics/i, `expected sentinel warning in stderr, got: ${cap.stderr()}`);
      assert.match(cap.stderr(), /repair/i, `expected stderr to mention command 'repair', got: ${cap.stderr()}`);
      assert.match(cap.stderr(), /event/i, `expected stderr to mention event evidence, got: ${cap.stderr()}`);

      const sinkDir = repo.journalSinkDir();
      const sinkText = fs.existsSync(sinkDir)
        ? fs
          .readdirSync(sinkDir)
          .filter((name) => name.endsWith(".ndjson"))
          .map((name) => fs.readFileSync(path.join(sinkDir, name), "utf8"))
          .join("\n")
        : "";

      assert.ok(sinkText.length > 0, "expected a journal sink to be populated");
      assert.match(sinkText, /missing journal begin|sentinel|forensic/i, `expected fallback forensic marker in journal sink, got: ${sinkText}`);
    } finally {
      repo.destroy();
    }
  });
});
