import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { migrateCarryOwnershipStore, migratePendingOwnershipStore } from "../../src/commands/doctor.js";
import { SodaError } from "../../src/errors.js";
import { worktreeName } from "../../src/git/head.js";
import { readArchive } from "../../src/pack/zip.js";
import { fs } from "../../src/platform/hostFs.js";
import { readCarryJournal } from "../../src/workspace/carryJournal.js";
import { writeJsonAtomic } from "../../src/workspace/pending.js";
import { carryJournalPath, pendingPath, repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

test("doctor backs up legacy carry and resets ownership while retaining its exact sides", async () => {
  const base = "1\n2\n3\n4\n5\n6\n7\n";
  const work = "1\nB\n3\nD\n5\nF\n7\n";
  const repo = new TestRepo({ seed: [["shared.txt", base, "seed"]] });
  try {
    repo.writeFile("shared.txt", work);
    const first = await repo.newCl("first owner");
    const second = await repo.newCl("second owner");
    assert.equal((await repo.runSd(["chunk", "-c", first, "shared.txt:2-2"])).status, 0);
    assert.equal((await repo.runSd(["chunk", "-c", second, "shared.txt:4-4"])).status, 0);
    const workspaceDir = repoWorkspaceDir(repo.cwd);
    const wtName = worktreeName(repo.cwd);
    const pendingFile = pendingPath(workspaceDir, wtName);
    const carryFile = carryJournalPath(workspaceDir, wtName);
    const pending = repo.readPending();
    const claims = Object.entries(pending.changelists)
      .filter(([, change]) => change.files.some((file) => file.depotPath === "//depot/shared.txt"))
      .map(([cl]) => cl);
    const files = [{
      repoRel: "shared.txt",
      cls: claims,
      action: "edit",
      base: Buffer.from(base).toString("base64"),
      ours: Buffer.from(work).toString("base64"),
    }];
    writeJsonAtomic(carryFile, { version: 1, files });
    const originalPending = fs.readFileSync(pendingFile);
    const originalCarry = fs.readFileSync(carryFile);
    const head = repo.runGit(["rev-parse", "HEAD"]).stdout;
    const index = repo.runGit(["ls-files", "--stage"]).stdout;

    await repo.runSd(["doctor", "fix"]);
    const migrated = readCarryJournal(workspaceDir, wtName);
    assert.ok(migrated);
    assert.deepEqual({
      version: migrated.version,
      files: migrated.files,
      pending: migrated.pending,
      livePending: fs.readFileSync(pendingFile),
      liveWork: repo.readFile("shared.txt"),
      head: repo.runGit(["rev-parse", "HEAD"]).stdout,
      index: repo.runGit(["ls-files", "--stage"]).stdout,
    }, {
      version: 2,
      files: [{ ...files[0], cls: ["default"] }],
      pending: {
        version: 3,
        changelists: {
          default: { ...pending.changelists.default, files: pending.changelists[first].files },
          [first]: { ...pending.changelists[first], files: [] },
          [second]: { ...pending.changelists[second], files: [] },
        },
      },
      livePending: originalPending,
      liveWork: work,
      head,
      index,
    });
    const archives = fs.readdirSync(path.join(workspaceDir, "journal"))
      .filter((name) => name.startsWith("carry-migration-") && name.endsWith(".dpk"));
    assert.equal(archives.length, 1);
    const archive = await readArchive(path.join(workspaceDir, "journal", archives[0]));
    assert.deepEqual({
      pending: archive.get(`workspace/worktrees/${wtName}/pending.json`),
      carry: archive.get(`workspace/worktrees/${wtName}/carry-journal.json`),
    }, { pending: originalPending, carry: originalCarry });
  } finally {
    repo.destroy();
  }
});

test("doctor resets untrusted legacy labels to default without interpreting them as current claims", async () => {
      const repo = new TestRepo({ seed: [["a.txt", "a\n", "seed"]] });
      try {
        await repo.open("edit", ["a.txt"], { content: "a2\n" });
        const workspaceDir = repoWorkspaceDir(repo.cwd);
        const wtName = worktreeName(repo.cwd);
        const carryFile = carryJournalPath(workspaceDir, wtName);
        const pendingFile = pendingPath(workspaceDir, wtName);
        writeJsonAtomic(carryFile, {
          version: 1,
          files: [{
            repoRel: "a.txt",
            cls: ["__proto__"],
            action: "edit",
            base: Buffer.from("a\n").toString("base64"),
            ours: Buffer.from("a2\n").toString("base64"),
          }],
        });
        const pending = fs.readFileSync(pendingFile);
        const carry = fs.readFileSync(carryFile);
        const work = repo.readFile("a.txt");
        const head = repo.runGit(["rev-parse", "HEAD"]).stdout;
        const index = repo.runGit(["ls-files", "--stage"]).stdout;
        const result = await migrateCarryOwnershipStore({ repoRoot: repo.cwd, workspaceDir, wtName });
        assert.ok(result.archive);
        const backup = await readArchive(result.archive);
        const migrated = readCarryJournal(workspaceDir, wtName);
        assert.ok(migrated);
        assert.deepEqual({
          version: migrated.version,
          cls: migrated.files[0].cls,
          snapshot: migrated.pending,
          archivedCarry: backup.get(`workspace/worktrees/${wtName}/carry-journal.json`),
          pending: fs.readFileSync(pendingFile),
          work: repo.readFile("a.txt"),
          head: repo.runGit(["rev-parse", "HEAD"]).stdout,
          index: repo.runGit(["ls-files", "--stage"]).stdout,
        }, {
          version: 2,
          cls: ["default"],
          snapshot: repo.readPending(),
          archivedCarry: carry,
          pending,
          work,
          head,
          index,
        });
  } finally {
    repo.destroy();
  }
});

for (const version of [1, 2]) {
  for (const order of ["pending-first", "carry-first"]) {
        test(`legacy pending ${version} and carry migrate ${order} with portable backups and stable retry`, async () => {
          const repo = new TestRepo({ seed: [["a.txt", "a\n", "seed"], ["unrelated.txt", "u\n", "unrelated"]] });
          try {
            await repo.open("edit", ["a.txt"], { content: "a2\n" });
            const cl = await repo.newCl("carry owner");
            assert.equal((await repo.runSd(["assign", "-c", cl, "a.txt"])).status, 0);
            assert.equal((await repo.runSd(["change", "-b", cl, "-d", "keep protection"])).status, 0);
            const pending = repo.readPending();
            const opened = pending.changelists[cl].files[0];
            assert.ok(opened);
            const header = { ...pending.changelists[cl], description: "retain this description" };
            const workspaceDir = repoWorkspaceDir(repo.cwd);
            const wtName = worktreeName(repo.cwd);
            const pendingFile = pendingPath(workspaceDir, wtName);
            const carryFile = carryJournalPath(workspaceDir, wtName);
            writeJsonAtomic(pendingFile, {
              version,
              changelists: { ...pending.changelists, [cl]: header },
              chunks: { evidence: "opaque legacy ownership" },
            });
            writeJsonAtomic(carryFile, {
              version: 1,
              files: [{
                repoRel: "a.txt", cls: [cl], action: opened.action,
                base: Buffer.from("a\n").toString("base64"),
                ours: Buffer.from("a2\n").toString("base64"),
              }],
            });
            repo.writeFile("unrelated.txt", "staged elsewhere\n");
            assert.equal(repo.runGit(["add", "unrelated.txt"]).status, 0);
            const originalPending = fs.readFileSync(pendingFile);
            const originalCarry = fs.readFileSync(carryFile);
            const head = repo.runGit(["rev-parse", "HEAD"]).stdout;
            const index = repo.runGit(["ls-files", "--stage"]).stdout;
            const ctx = { repoRoot: repo.cwd, workspaceDir, wtName };
            const first = order === "pending-first"
              ? await migratePendingOwnershipStore(ctx)
              : await migrateCarryOwnershipStore(ctx);
            assert.ok(first.archive);
            assert.deepEqual(
              fs.readFileSync(order === "pending-first" ? carryFile : pendingFile),
              order === "pending-first" ? originalCarry : originalPending,
            );
            const second = order === "pending-first"
              ? await migrateCarryOwnershipStore(ctx)
              : await migratePendingOwnershipStore(ctx);
            assert.ok(second.archive);
            const backup = await readArchive(first.archive);
            const live = repo.readPending();
            const journal = readCarryJournal(workspaceDir, wtName);
            assert.ok(journal);
            assert.deepEqual({
              version: live.version,
              files: live.changelists.default.files,
              header: live.changelists[cl],
              carryVersion: journal.version,
              carryFiles: journal.files,
              snapshot: journal.pending,
              archivedPending: backup.get(`workspace/worktrees/${wtName}/pending.json`),
              archivedCarry: backup.get(`workspace/worktrees/${wtName}/carry-journal.json`),
              file: repo.readFile("a.txt"),
              unrelated: repo.readFile("unrelated.txt"),
              head: repo.runGit(["rev-parse", "HEAD"]).stdout,
              index: repo.runGit(["ls-files", "--stage"]).stdout,
            }, {
              version: 3,
              files: [opened],
              header: { ...header, files: [] },
              carryVersion: 2,
              carryFiles: [{
                repoRel: "a.txt", cls: ["default"], action: opened.action,
                base: Buffer.from("a\n").toString("base64"),
                ours: Buffer.from("a2\n").toString("base64"),
              }],
              snapshot: {
                version: 3,
                changelists: {
                  default: { ...pending.changelists.default, files: [opened], blocks: header.blocks },
                  [cl]: { ...header, files: [] },
                },
              },
              archivedPending: originalPending,
              archivedCarry: originalCarry,
              file: "a2\n",
              unrelated: "staged elsewhere\n",
              head,
              index,
            });
            const beforeRetryPending = fs.readFileSync(pendingFile);
            const beforeRetryCarry = fs.readFileSync(carryFile);
            const pendingRetry = await migratePendingOwnershipStore(ctx);
            const carryRetry = await migrateCarryOwnershipStore(ctx);
            assert.deepEqual({
              pendingChanged: pendingRetry.changed,
              carryChanged: carryRetry.changed,
              pending: fs.readFileSync(pendingFile),
              carry: fs.readFileSync(carryFile),
            }, {
              pendingChanged: false,
              carryChanged: false,
              pending: beforeRetryPending,
              carry: beforeRetryCarry,
            });
            if (order === "carry-first") {
              const secondBackup = await readArchive(second.archive);
              assert.deepEqual(
                secondBackup.get(`workspace/worktrees/${wtName}/carry-journal.json`),
                beforeRetryCarry,
              );
            }
          } finally {
            repo.destroy();
          }
        });
  }
}

test("pending migration retains legacy state when the carry schema is newer", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "a\n", "seed"]] });
  try {
        await repo.open("edit", ["a.txt"], { content: "a2\n" });
        const workspaceDir = repoWorkspaceDir(repo.cwd);
        const wtName = worktreeName(repo.cwd);
        const pendingFile = pendingPath(workspaceDir, wtName);
        const carryFile = carryJournalPath(workspaceDir, wtName);
        writeJsonAtomic(pendingFile, { ...repo.readPending(), version: 2 });
        writeJsonAtomic(carryFile, { version: 3 });
        const pending = fs.readFileSync(pendingFile);
        const carry = fs.readFileSync(carryFile);
        const work = repo.readFile("a.txt");
        const head = repo.runGit(["rev-parse", "HEAD"]).stdout;
        const index = repo.runGit(["ls-files", "--stage"]).stdout;
        let failure: SodaError | undefined;
        try {
          await migratePendingOwnershipStore({ repoRoot: repo.cwd, workspaceDir, wtName });
        } catch (cause) {
          if (!(cause instanceof SodaError)) {
            throw cause;
          }
          failure = cause;
        }
        assert.deepEqual({
          code: failure?.code,
          pending: fs.readFileSync(pendingFile),
          carry: fs.readFileSync(carryFile),
          work: repo.readFile("a.txt"),
          head: repo.runGit(["rev-parse", "HEAD"]).stdout,
          index: repo.runGit(["ls-files", "--stage"]).stdout,
        }, {
          code: "CARRY_SCHEMA_UNSUPPORTED",
          pending,
          carry,
          work,
          head,
          index,
        });
  } finally {
        repo.destroy();
  }
});
