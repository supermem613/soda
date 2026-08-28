import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import type { JsonObject } from "../../src/domain/json.js";

import { registerStatus } from "../../src/commands/status.js";

// Capture host mirroring test/unit/doctor.test.ts: records stdout and the exit
// code so a command can be driven in-process and its JSON result inspected.
function createHost(home: string) {
  let stdout = "";
  let exitCodeValue = 0;
  return {
    host: {
      out: (text: string) => {
        stdout += text;
      },
      err: () => {},
      setExitCode: (code: number) => {
        exitCodeValue = code;
      },
      exit: (code: number) => {
        throw new Error(`unexpected exit ${code}`);
      },
      exitCode: () => exitCodeValue,
      homeDir: () => home,
    },
    readJson: () =>
      /* SAFETY: asserted as { ok: boolean; command: string; error?: string; data?: { summary: JsonObject }; }. */ JSON.parse(stdout) as {
        ok: boolean;
        command: string;
        error?: string;
        data?: { summary: JsonObject };
      },
    raw: () => stdout,
    exitCode: () => exitCodeValue,
  };
}

describe("sd status — empty orphaned sidequest husk (no .git)", () => {
  it("reports the terminal orphaned husk instead of a bare not-in-git error", async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-status-empty-husk-"));
    try {
      const home = path.join(dir, "home");
      const repo = path.join(dir, "repo");
      const husk = path.join(home, ".sd", "sidequests", "feat");
      fs.mkdirSync(path.join(repo, ".git"), { recursive: true });
      // The husk is a hollow shell: a from-inside finish removed both the
      // worktree checkout AND its .git link, leaving an empty directory the
      // reclaim sweep has not collected yet. With no .git it cannot resolve as a
      // git repository, which is the exact state that produced a bare
      // "not in a git repository" error before this fix.
      fs.mkdirSync(husk, { recursive: true });

      const mergedCommit = "a".repeat(40);
      fs.mkdirSync(path.join(home, ".sd"), { recursive: true });
      fs.writeFileSync(
        path.join(home, ".sd", "sidequests.json"),
        JSON.stringify({
          version: 2,
          sidequests: {
            feat: {
              name: "feat",
              path: husk,
              wtName: "feat",
              repoRoot: repo,
              stream: "feat",
              originStream: "default",
              baseSha: "0".repeat(40),
              state: "orphaned",
              mergedCommit,
            },
          },
        }),
        "utf8",
      );

      const capture = createHost(home);
      await registerStatus({ workingDir: husk, host: capture.host })();

      const out = capture.readJson();
      assert.equal(capture.exitCode(), 0, `status must succeed from inside an empty husk, got: ${capture.raw()}`);
      assert.equal(out.ok, true, "status returns a structured result, not a not-in-git error");
      const summary = out.data!.summary;
      assert.equal(summary.sidequestState, "orphaned", "status reports the terminal orphaned husk");
      assert.equal(summary.terminal, true, "status marks the empty husk as a terminal worktree");
      assert.equal(summary.clean, true, "the empty husk reports clean");
      assert.equal(summary.sidequestOutcome, "finished", "an empty husk with a merge commit reads as finished");
      assert.equal(summary.sidequestName, "feat", "status reports the sidequest name from the registry entry");
      assert.equal(summary.sidequestStream, "feat", "status reports the sidequest stream from the registry entry");
      assert.equal(summary.mergeCommit, mergedCommit, "status reports the fold merge commit for the husk");
      const mainRepo = /* SAFETY: asserted as Record<string, string | null>. */ summary.mainRepo as Record<string, string | null>;
      assert.equal(mainRepo.root, repo, "status reports the origin repo root from the registry entry");
      assert.equal(mainRepo.name, "repo", "status reports the origin repo basename when no remote is configured");
      assert.equal(mainRepo.repository, null, "status reports null origin repository when no remote is configured");
      assert.equal(mainRepo.remoteUrl, null, "status reports null origin remote URL when no remote is configured");
      assert.match(String(summary.reclaimHint), /sd doctor fix|start a new sidequest/, "status includes a reclaim hint");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
