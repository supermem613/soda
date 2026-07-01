import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";

import { TestRepo } from "../harness.js";

describe("blackbox sentinel fallback", () => {
  it("warns and leaves a fallback forensic record when a non-exempt command finishes without blackboxEventId", async () => {
    const repo = new TestRepo();
    try {
      const result = await repo.runCliHarness(["config"], {
        skipBlackboxContract: true,
        cliOverrides: { blackboxEventId: undefined },
      });

      assert.equal(result.status, 0, result.stderr || result.stdout);

      const sinkDir = repo.blackboxSinkDir();
      const sinkText = fs.existsSync(sinkDir)
        ? fs
          .readdirSync(sinkDir)
          .filter((name) => name.endsWith(".ndjson"))
          .map((name) => fs.readFileSync(path.join(sinkDir, name), "utf8"))
          .join("\n")
        : "";

      assert.match(result.stderr, /missing blackbox begin|sentinel forensics/i, `expected sentinel warning in stderr, got: ${result.stderr}`);
      assert.match(result.stderr, /config/i, `expected stderr to mention command 'config', got: ${result.stderr}`);
      assert.match(result.stderr, /event/i, `expected stderr to mention event evidence, got: ${result.stderr}`);
      assert.ok(sinkText.length > 0, "expected a blackbox sink to be populated");
      assert.match(sinkText, /missing blackbox begin|sentinel|forensic/i, `expected fallback forensic marker in blackbox sink, got: ${sinkText}`);
    } finally {
      repo.destroy();
    }
  });
});
