import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { appendRecord } from "../../src/journal/log.js";
import { JOURNAL_SCHEMA_VERSION, type JournalEndRecord } from "../../src/journal/types.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

describe("sd recovery scan", () => {
  it("inventories sidequest and shelf recovery artifacts without mutating", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-recovery-scan-"));
    try {
      const start = await repo.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      await repo.open("edit", ["README.md"], { content: "edited\n" });
      const shelve = await repo.runSd(["shelf", "save", "default"]);
      assert.equal(shelve.status, 0, shelve.stderr || shelve.stdout);

      const scan = await repo.runSd(["recovery", "scan"]);
      assert.equal(scan.status, 0, scan.stderr || scan.stdout);
      const data = /* SAFETY: asserted as { sidequests: Array<{ name: string; worktreeExists: boolean; streamTip: string | null }>; shelves: Array<{ id: string; sourceCl: string }>; count: number; }. */ JSON.parse(scan.stdout).data as {
        sidequests: Array<{ name: string; worktreeExists: boolean; streamTip: string | null }>;
        shelves: Array<{ id: string; sourceCl: string }>;
        count: number;
      };
      assert.ok(data.sidequests.some((entry) => entry.name === "feat" && entry.worktreeExists && entry.streamTip));
      assert.ok(data.shelves.length >= 1);
      assert.ok(data.shelves.every((entry) => entry.id.startsWith("s-")));
      assert.ok(data.count >= 2);
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("reports journaled lock-compromise failures as recovery evidence", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    try {
      const eventId = "evt-lock-compromised";
      appendRecord(repo.journalSinkDir(), {
        v: JOURNAL_SCHEMA_VERSION,
        type: "begin",
        eventId,
        ts: "2026-01-01T00:00:01.000Z",
        command: "sync",
        argv: ["sync"],
        cwd: repo.cwd,
        worktree: "default",
        pid: 1,
        recovery: {
          repoRoot: repo.cwd,
          workspaceDir: repoWorkspaceDir(repo.cwd),
          stream: "default",
          head: "abc123",
          ref: "refs/heads/main",
        },
      });
      appendRecord(repo.journalSinkDir(), /* SAFETY: asserted as JournalEndRecord. */ {
        v: JOURNAL_SCHEMA_VERSION,
        type: "end",
        eventId,
        ts: "2026-01-01T00:00:02.000Z",
        status: "error",
        exitCode: 2,
        durationMs: 1000,
        errorMessage: "Unable to update lock within the stale threshold",
        error: {
          name: "Error",
          code: "ECOMPROMISED",
          stack: "Error: Unable to update lock within the stale threshold",
        },
        recovery: {
          repoRoot: repo.cwd,
          workspaceDir: repoWorkspaceDir(repo.cwd),
          stream: "default",
          head: "abc123",
          ref: "refs/heads/main",
        },
      } as JournalEndRecord);

      const scan = await repo.runSd(["recovery", "scan"]);
      assert.equal(scan.status, 0, scan.stderr || scan.stdout);
      const data = /* SAFETY: asserted as { lockCompromises?: Array<{ kind: string; eventId: string; command: string; worktree: string | null; stream?: string; head?: string; errorName: string; errorCode: string; message: string; action: string; }>; count: number; }. */ JSON.parse(scan.stdout).data as {
        lockCompromises?: Array<{
          kind: string;
          eventId: string;
          command: string;
          worktree: string | null;
          stream?: string;
          head?: string;
          errorName: string;
          errorCode: string;
          message: string;
          action: string;
        }>;
        count: number;
      };
      assert.ok(data.lockCompromises && data.lockCompromises.length > 0, "recovery scan reports lock compromise evidence");
      assert.deepEqual(data.lockCompromises[0], {
        kind: "journal-lock-compromise",
        eventId,
        command: "sync",
        worktree: "default",
        stream: "default",
        head: "abc123",
        errorName: "Error",
        errorCode: "ECOMPROMISED",
        message: "Unable to update lock within the stale threshold",
        action: `inspect with sd journal ${eventId}; do not delete .lock while another sd process may be active`,
      });
      assert.ok(data.count >= 1, "lock compromise evidence contributes to recovery artifact count");
    } finally {
      repo.destroy();
    }
  });
});
