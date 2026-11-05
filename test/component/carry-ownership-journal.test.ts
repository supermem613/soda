import assert from "node:assert/strict";
import test from "node:test";
import { TestRepo } from "./harness.js";
import { worktreeName } from "../../src/git/head.js";
import { SodaError } from "../../src/errors.js";
import { fs } from "../../src/platform/hostFs.js";
import { readCarryJournal, writeCarryJournal } from "../../src/workspace/carryJournal.js";
import { readPending, writeJsonAtomic } from "../../src/workspace/pending.js";
import { carryJournalPath, pendingPath, repoWorkspaceDir } from "../../src/workspace/paths.js";

test("carry journal retains split checkpoints and opened metadata after pending pruning", async () => {
  const base = "1\n2\n3\n4\n5\n6\n7\n";
  const work = "1\nB\n3\nD\n5\nF\n7\n";
  const repo = new TestRepo({ seed: [["shared.txt", base, "seed"]] });
  try {
    repo.writeFile("shared.txt", work);
    const first = await repo.newCl("first owner");
    const second = await repo.newCl("second owner");
    assert.equal((await repo.runSd(["chunk", "-c", first, "shared.txt:2-2"])).status, 0);
    assert.equal((await repo.runSd(["chunk", "-c", second, "shared.txt:4-4"])).status, 0);
    const pending = repo.readPending();
    const files = [{
      repoRel: "shared.txt",
      cls: Object.entries(pending.changelists)
        .filter(([, change]) => change.files.some((file) => file.depotPath === "//depot/shared.txt"))
        .map(([cl]) => cl),
      action: "edit",
      base: Buffer.from(base).toString("base64"),
      ours: Buffer.from(work).toString("base64"),
    }];
    const workspaceDir = repoWorkspaceDir(repo.cwd);
    const wtName = worktreeName(repo.cwd);
    const head = repo.runGit(["rev-parse", "HEAD"]).stdout;
    writeCarryJournal(workspaceDir, wtName, files);

    const pruned = structuredClone(pending);
    for (const change of Object.values(pruned.changelists)) {
      change.files = [];
    }
    delete pruned.ownership;
    writeJsonAtomic(pendingPath(workspaceDir, wtName), pruned);

    assert.deepEqual(readCarryJournal(workspaceDir, wtName), { version: 2, files, pending });
    assert.deepEqual(repo.readPending(), pruned);
    assert.equal(repo.readFile("shared.txt"), work);
    assert.equal(repo.runGit(["rev-parse", "HEAD"]).stdout, head);
  } finally {
    repo.destroy();
  }
});

test("carry journal rejects malformed v2 custody without changing the journal", async () => {
  const repo = new TestRepo();
  try {
    assert.equal((await repo.runSd(["init"])).status, 0);
    const workspaceDir = repoWorkspaceDir(repo.cwd);
    const wtName = worktreeName(repo.cwd);
    const store = carryJournalPath(workspaceDir, wtName);
    writeJsonAtomic(store, {
      version: 2,
      files: [{ repoRel: "../outside", cls: ["owner"], action: "edit", base: "", ours: null }],
      pending: readPending(workspaceDir, wtName),
    });
    const raw = fs.readFileSync(store, "utf8");
    const issues = ["files.0.repoRel: must be a safe repo-relative POSIX path"];

    let caught: unknown;
    try {
      readCarryJournal(workspaceDir, wtName);
    } catch (error) {
      caught = error;
    }
    assert.ok(caught instanceof SodaError);
    assert.equal(caught.code, "CARRY_STATE_INVALID");
    assert.equal(caught.message, `${store}: invalid carry journal (${issues.join("; ")}).`);
    assert.equal(caught.hint, "Run sd doctor. Restore the verified carry-state archive before retrying.");
    assert.deepEqual(caught.detail, { code: "CARRY_STATE_INVALID", store, issues });
    assert.equal(fs.readFileSync(store, "utf8"), raw);
  } finally {
    repo.destroy();
  }
});

test("carry journal rejects legacy schema with migration guidance and preserves bytes", async () => {
  const repo = new TestRepo();
  try {
    assert.equal((await repo.runSd(["init"])).status, 0);
    const workspaceDir = repoWorkspaceDir(repo.cwd);
    const wtName = worktreeName(repo.cwd);
    const store = carryJournalPath(workspaceDir, wtName);
    writeJsonAtomic(store, { version: 1, files: [] });
    const raw = fs.readFileSync(store, "utf8");

    let caught: unknown;
    try {
      readCarryJournal(workspaceDir, wtName);
    } catch (error) {
      caught = error;
    }
    assert.ok(caught instanceof SodaError);
    assert.equal(caught.code, "CARRY_SCHEMA_UNSUPPORTED");
    assert.equal(caught.message, `${store}: carry journal schema version 1 is not supported.`);
    assert.equal(caught.hint, "Run sd doctor fix with the upgraded Soda CLI. Keep the in-flight carry journal until migration is verified.");
    assert.deepEqual(caught.detail, { code: "CARRY_SCHEMA_UNSUPPORTED", store, version: 1, currentVersion: 2 });
    assert.equal(fs.readFileSync(store, "utf8"), raw);
  } finally {
    repo.destroy();
  }
});

test("carry journal rejects future schema with upgrade guidance and preserves bytes", async () => {
  const repo = new TestRepo();
  try {
    assert.equal((await repo.runSd(["init"])).status, 0);
    const workspaceDir = repoWorkspaceDir(repo.cwd);
    const wtName = worktreeName(repo.cwd);
    const store = carryJournalPath(workspaceDir, wtName);
    writeJsonAtomic(store, { version: 3, files: [] });
    const raw = fs.readFileSync(store, "utf8");

    let caught: unknown;
    try {
      readCarryJournal(workspaceDir, wtName);
    } catch (error) {
      caught = error;
    }
    assert.ok(caught instanceof SodaError);
    assert.equal(caught.code, "CARRY_SCHEMA_UNSUPPORTED");
    assert.equal(caught.message, `${store}: carry journal schema version 3 is not supported.`);
    assert.equal(caught.hint, "Run sd doctor to inspect the state, then upgrade Soda to a version that supports it.");
    assert.deepEqual(caught.detail, { code: "CARRY_SCHEMA_UNSUPPORTED", store, version: 3, currentVersion: 2 });
    assert.equal(fs.readFileSync(store, "utf8"), raw);
  } finally {
    repo.destroy();
  }
});
