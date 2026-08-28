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
  type AssertionContract = { data: DoctorRecord[] };
return (/* SAFETY: asserted as AssertionContract. */ JSON.parse(stdout) as AssertionContract).data;
}

function pendingStateFixture(repo: TestRepo) {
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
      assert.equal((await repo.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");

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

  it("removes only empty orphan ledgers under fix and leaves pending-bearing ledgers for manual repair", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      assert.equal((await repo.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");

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

      const fix = await repo.runSd(["doctor", "fix"]);
      assert.equal(fix.status, 1, fix.stdout);
      const records = doctorData(fix.stdout);
      const fixRecords = records.filter((record) => record.name === "worktree-ledger" && record.recordType === "fix");
      assert.equal(fixRecords.length, 2, "doctor fix emits worktree-ledger fix records for both outcomes");

      const removedRecord = fixRecords.find((record) => record.path === emptyLedgerDir);
      assert.ok(removedRecord, "doctor fix reports removal of the empty orphan ledger");
      assert.equal(removedRecord!.ok, true);
      assert.match(removedRecord!.detail.toLowerCase(), /remove|removed/i);

      const retainedRecord = fixRecords.find((record) => record.path === pendingLedgerDir);
      assert.ok(retainedRecord, "doctor fix reports retention of the pending-bearing orphan ledger");
      assert.equal(retainedRecord!.ok, false);
      assert.match(retainedRecord!.detail.toLowerCase(), /retain|pending|manual/i);

      assert.ok(!fs.existsSync(emptyLedgerDir), "doctor fix removes the empty orphan ledger directory");
      assert.ok(fs.existsSync(pendingLedgerDir), "doctor fix retains the pending-bearing orphan ledger directory");
      assert.ok(fs.existsSync(path.join(pendingLedgerDir, "pending.json")), "doctor fix retains the pending-bearing ledger content");
    } finally {
      repo.destroy();
    }
  });

  it("reports a worktree-ledger record for a prunable Git worktree registration", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      assert.equal((await repo.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");

      const worktreeDir = path.join(repo.cwd, "linked-worktree");
      const worktreeAdd = await repo.runGit(["worktree", "add", "--detach", worktreeDir]);
      assert.equal(worktreeAdd.status, 0, `${worktreeAdd.stdout}\n${worktreeAdd.stderr}`);

      const ledgerDir = path.join(repo.workspaceRepoDir(), "worktrees", "linked-worktree");
      fs.mkdirSync(ledgerDir, { recursive: true });

      fs.rmSync(worktreeDir, { recursive: true, force: true });

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = doctorData(read.stdout);
      const issueRecords = records.filter((record) => record.name === "worktree-ledger" && record.recordType !== "fix");
      const issue = issueRecords.find((record) => record.path === ledgerDir);
      assert.ok(issue, "doctor reports a structured worktree-ledger record for the prunable worktree registration");
      assert.equal(issue!.ok, false);
      const detail = `${issue!.detail ?? ""} ${issue!.hint ?? ""}`.toLowerCase();
      assert.match(detail, /prune|prunable|missing|worktree|registration|git/i);
    } finally {
      repo.destroy();
    }
  });

  it("retains a corrupt worktree-ledger pending state under doctor and doctor fix", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    try {
      assert.equal((await repo.runSd(["doctor", "fix"])).status, 0, "doctor fix adopts the repo");

      const ledgerDir = path.join(repo.workspaceRepoDir(), "worktrees", "corrupt-pending");
      fs.mkdirSync(ledgerDir, { recursive: true });
      const pendingPath = path.join(ledgerDir, "pending.json");
      const corruptBody = "{not valid json";
      fs.writeFileSync(pendingPath, corruptBody, "utf8");

      const read = await repo.runSd(["doctor"]);
      assert.equal(read.status, 1, read.stdout);
      const records = doctorData(read.stdout);
      const issueRecords = records.filter((record) => record.name === "worktree-ledger" && record.recordType !== "fix");
      const issue = issueRecords.find((record) => record.path === ledgerDir);
      assert.ok(issue, "doctor reports a structured worktree-ledger record for unreadable pending.json");
      assert.equal(issue!.ok, false);
      const detail = `${issue!.detail ?? ""} ${issue!.hint ?? ""}`.toLowerCase();
      assert.match(detail, /corrupt|unreadable|pending|json/i);

      assert.ok(fs.existsSync(ledgerDir), "plain doctor keeps the ledger directory");
      assert.ok(fs.existsSync(pendingPath), "plain doctor keeps corrupt pending.json");

      const fix = await repo.runSd(["doctor", "fix"]);
      assert.equal(fix.status, 1, fix.stdout);
      const fixRecords = doctorData(fix.stdout).filter((record) => record.name === "worktree-ledger" && record.recordType === "fix");
      const retainedFix = fixRecords.find((record) => record.path === ledgerDir);
      assert.ok(retainedFix, "doctor fix emits a retained worktree-ledger fix record");
      assert.equal(retainedFix!.ok, false);
      assert.equal(fs.readFileSync(pendingPath, "utf8"), corruptBody, "doctor fix leaves corrupt pending.json unchanged");
    } finally {
      repo.destroy();
    }
  });
});
