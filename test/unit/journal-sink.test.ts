import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { runGitRaw } from "../../src/platform/proc.js";
import { makeCaptureHost } from "../../src/platform/host.js";
import { beginJournalCapture } from "../../src/runtime.js";
import { profileJournalDir } from "../../src/config/paths.js";

function runGit(cwd: string, args: string[]): void {
  const result = runGitRaw(args, { cwd });
  assert.equal(result.status, 0, result.stderr);
}

describe("journal sink on an uninitialized (git-only) repo", () => {
  it("routes capture to the profile journal and never creates the repo .sd", () => {
    const repoRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-journal-sink-repo-")));
    const homeDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-journal-sink-home-")));
    try {
      runGit(repoRoot, ["init"]);
      runGit(repoRoot, ["config", "--local", "user.name", "tester"]);
      runGit(repoRoot, ["config", "--local", "user.email", "tester@example.invalid"]);
      fs.writeFileSync(path.join(repoRoot, "a.txt"), "alpha\n");
      runGit(repoRoot, ["add", "."]);
      runGit(repoRoot, ["commit", "-qm", "seed"]);

      const captureHost = makeCaptureHost({ homeDir });
      // "submit" is a non-exempt command, so capture actually runs.
      const capture = beginJournalCapture(
        "submit",
        { workingDir: repoRoot, host: captureHost.host },
      );

      assert.ok(capture, "journal capture started for a non-exempt command");
      assert.equal(
        capture!.dir,
        profileJournalDir(homeDir),
        "uninitialized repo routes journal capture to the profile journal",
      );
      const beginFiles = fs.readdirSync(profileJournalDir(homeDir));
      assert.ok(beginFiles.length > 0, "a begin record was written into the profile journal");
      assert.equal(
        fs.existsSync(path.join(repoRoot, ".sd")),
        false,
        "the repo .sd is never created by journal capture on an uninitialized repo",
      );
    } finally {
      fs.rmSync(repoRoot, { recursive: true, force: true });
      fs.rmSync(homeDir, { recursive: true, force: true });
    }
  });
});
