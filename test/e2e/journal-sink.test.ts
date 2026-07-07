import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { profileJournalDir } from "../../src/config/paths.js";
import { readRecords } from "../../src/journal/log.js";
import { makeCaptureHost } from "../../src/platform/host.js";
import { fs } from "../../src/platform/hostFs.js";
import { beginJournalCapture } from "../../src/runtime.js";
import { TestRepo } from "./harness.js";

describe("journal sink memory coverage", () => {
  it("routes capture to the profile journal and avoids creating a repo .sd for an uninitialized repo", () => {
    const repo = new TestRepo({ autoInit: false });
    try {
      const captureHost = makeCaptureHost({ homeDir: repo.home });
      const capture = beginJournalCapture("submit", {
        workingDir: repo.cwd,
        host: captureHost.host,
      });

      assert.ok(capture, "journal capture started for a non-exempt command");
      assert.equal(
        capture!.dir,
        profileJournalDir(repo.home),
        "uninitialized repo routes journal capture to the profile journal",
      );
      const records = readRecords(capture!.dir);
      assert.ok(
        records.some((record) => record.type === "begin" && record.command === "submit"),
        "a begin record was written into the profile journal",
      );
      assert.equal(
        fs.existsSync(path.join(repo.cwd, ".sd")),
        false,
        "the repo .sd is never created by journal capture on an uninitialized repo",
      );
    } finally {
      repo.destroy();
    }
  });
});
