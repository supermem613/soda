import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import path from "node:path";
import { describe, it } from "node:test";

import { TestRepo } from "./harness.js";

interface DoctorRecord {
  recordType?: string;
  name: string;
  ok: boolean;
  detail: string;
  hint?: string;
  action?: string;
  path?: string;
}

function doctorData(stdout: string): DoctorRecord[] {
  return (JSON.parse(stdout) as { data: DoctorRecord[] }).data;
}

function pendingStateFixture(repo: TestRepo): unknown {
  return {
    version: 2,
    changelists: {
      default: {
        description: "<created by soda; use 'sd change' to add description>",
        files: [
          {
            workspacePath: path.join(repo.cwd, "app.txt"),
            depotPath: "app.txt",
            action: "edit",
            type: "text",
            haveRev: "head",
            openedAt: new Date(0).toISOString(),
          },
        ],
        createdAt: new Date(0).toISOString(),
        updatedAt: new Date(0).toISOString(),
      },
    },
    chunkOwnership: {},
  };
}

describe("doctor worktree ledger component tests", () => {
  it("reports orphaned worktree ledgers without mutating them", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      assert.equal((await repo.runSd(["doctor", "--fix"])).status, 0, "doctor --fix adopts the repo");

      const worktreesRoot = path.join(repo.workspaceRepoDir(), "worktrees");
      const emptyLedgerDir = path.join(worktreesRoot, "empty-orphan");
      const pendingLedgerDir = path.join(worktreesRoot, "pending-orphan");
      fs.mkdirSync(emptyLedgerDir, { recursive: true });
      fs.mkdirSync(pendingLedgerDir, { recursive: true });
      fs.writeFileSync(
        path.join(pendingLedgerDir, "pending.json"),
        `${JSON.stringify(pendingStateFixture(repo), null, 2)}\n`,
        "utf8",
      );

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = doctorData(read.stdout);
      const issueRecords = records.filter((record) => record.name === "worktree-ledger" && record.recordType !== "fix");
      assert.equal(issueRecords.length, 2, "doctor reports both orphan worktree ledgers");

      const emptyIssue = issueRecords.find((record) => record.path === emptyLedgerDir);
      assert.ok(emptyIssue, "doctor reports the empty orphan ledger");
      assert.equal(emptyIssue!.ok, false);
      assert.match(emptyIssue!.detail.toLowerCase(), /empty|reclaim|remove/i);
      assert.match((emptyIssue!.action ?? emptyIssue!.detail).toLowerCase(), /remove|reclaim/i);

      const pendingIssue = issueRecords.find((record) => record.path === pendingLedgerDir);
      assert.ok(pendingIssue, "doctor reports the pending-bearing orphan ledger");
      assert.equal(pendingIssue!.ok, false);
      assert.match(pendingIssue!.detail.toLowerCase(), /pending|retain|manual|remain/i);
      assert.match((pendingIssue!.action ?? pendingIssue!.detail).toLowerCase(), /manual|retain|inspect/i);

      assert.ok(fs.existsSync(emptyLedgerDir), "plain doctor leaves the empty orphan ledger in place");
      assert.ok(fs.existsSync(pendingLedgerDir), "plain doctor leaves the pending-bearing ledger in place");
    } finally {
      repo.destroy();
    }
  });

  it("removes only empty orphan ledgers under --fix and leaves pending-bearing ledgers for manual repair", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      assert.equal((await repo.runSd(["doctor", "--fix"])).status, 0, "doctor --fix adopts the repo");

      const worktreesRoot = path.join(repo.workspaceRepoDir(), "worktrees");
      const emptyLedgerDir = path.join(worktreesRoot, "empty-orphan");
      const pendingLedgerDir = path.join(worktreesRoot, "pending-orphan");
      fs.mkdirSync(emptyLedgerDir, { recursive: true });
      fs.mkdirSync(pendingLedgerDir, { recursive: true });
      fs.writeFileSync(
        path.join(pendingLedgerDir, "pending.json"),
        `${JSON.stringify(pendingStateFixture(repo), null, 2)}\n`,
        "utf8",
      );

      const fix = await repo.runSd(["doctor", "--fix"]);
      assert.equal(fix.status, 1, fix.stdout);
      const records = doctorData(fix.stdout);
      const fixRecords = records.filter((record) => record.name === "worktree-ledger" && record.recordType === "fix");
      assert.equal(fixRecords.length, 2, "doctor --fix emits worktree-ledger fix records for both outcomes");

      const removedRecord = fixRecords.find((record) => record.path === emptyLedgerDir);
      assert.ok(removedRecord, "doctor --fix reports removal of the empty orphan ledger");
      assert.equal(removedRecord!.ok, true);
      assert.match(removedRecord!.detail.toLowerCase(), /remove|removed/i);

      const retainedRecord = fixRecords.find((record) => record.path === pendingLedgerDir);
      assert.ok(retainedRecord, "doctor --fix reports retention of the pending-bearing orphan ledger");
      assert.equal(retainedRecord!.ok, false);
      assert.match(retainedRecord!.detail.toLowerCase(), /retain|pending|manual/i);

      assert.ok(!fs.existsSync(emptyLedgerDir), "doctor --fix removes the empty orphan ledger directory");
      assert.ok(fs.existsSync(pendingLedgerDir), "doctor --fix retains the pending-bearing orphan ledger directory");
      assert.ok(fs.existsSync(path.join(pendingLedgerDir, "pending.json")), "doctor --fix retains the pending-bearing ledger content");
    } finally {
      repo.destroy();
    }
  });
});
