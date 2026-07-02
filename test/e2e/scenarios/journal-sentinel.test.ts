import { strict as assert } from "node:assert";
import { fs } from "../../../src/platform/hostFs.js";
import path from "node:path";
import { describe, it } from "node:test";

import { TestRepo } from "../harness.js";

describe("journal sentinel fallback", () => {
  it("warns and leaves a fallback forensic record when a non-exempt command finishes without journalEventId", async () => {
    const repo = new TestRepo();
    try {
      const result = await repo.runCliHarness(["config"], {
        skipJournalContract: true,
        cliOverrides: { journalEventId: undefined },
      });

      assert.equal(result.status, 0, result.stderr || result.stdout);

      const sinkDir = repo.journalSinkDir();
      const sinkText = fs.existsSync(sinkDir)
        ? fs
          .readdirSync(sinkDir)
          .filter((name) => name.endsWith(".ndjson"))
          .map((name) => fs.readFileSync(path.join(sinkDir, name), "utf8"))
          .join("\n")
        : "";

      assert.match(result.stderr, /missing journal begin|sentinel forensics/i, `expected sentinel warning in stderr, got: ${result.stderr}`);
      assert.match(result.stderr, /config/i, `expected stderr to mention command 'config', got: ${result.stderr}`);
      assert.match(result.stderr, /event/i, `expected stderr to mention event evidence, got: ${result.stderr}`);
      assert.ok(sinkText.length > 0, "expected a journal sink to be populated");
      assert.match(sinkText, /missing journal begin|sentinel|forensic/i, `expected fallback forensic marker in journal sink, got: ${sinkText}`);
    } finally {
      repo.destroy();
    }
  });
});
