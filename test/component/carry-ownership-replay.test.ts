import assert from "node:assert/strict";
import test from "node:test";
import path from "node:path";
import { fs, getHostFs } from "../../src/platform/hostFs.js";
import { worktreeName } from "../../src/git/head.js";
import { pal } from "../../src/git/pal.js";
import { readCarryJournal, writeCarryJournal } from "../../src/workspace/carryJournal.js";
import { parsePendingV3, writeJsonAtomic } from "../../src/workspace/pending.js";
import { carryJournalPath, pendingPath, repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

const base = "1\n2\n3\n4\n5\n6\n7\n";
const work = "1\nB\n3\n4\n5\nF\n7\n";

test("failed native rebase keeps newer editor bytes and captured split ownership in custody", async (t) => {
  const repo = new TestRepo({ seed: [["shared.txt", base, "seed"], ["base.txt", "base\n", "base"]] });
  t.after(() => repo.destroy());
  assert.equal((await repo.runSd(["stream", "create", "feature"])).status, 0);
  await repo.open("edit", ["base.txt"], { content: "stream\n" });
  assert.equal((await repo.runSd(["submit", "-d", "stream edit"])).status, 0);
  assert.equal((await repo.runSd(["stream", "switch", "default"])).status, 0);
  await repo.open("edit", ["base.txt"], { content: "incoming\n" });
  assert.equal((await repo.runSd(["submit", "-d", "incoming edit"])).status, 0);
  assert.equal((await repo.runSd(["stream", "switch", "feature"])).status, 0);
  repo.writeFile("shared.txt", work);
  const first = await repo.newCl("first");
  assert.equal((await repo.runSd(["chunk", "-c", first, "shared.txt:2-2"])).status, 0);
  const second = await repo.newCl("second");
  assert.equal((await repo.runSd(["chunk", "-c", second, "shared.txt:6-6"])).status, 0);
  const pending = repo.readPending();
  const rebase = pal.merge.rebaseOnto.bind(pal.merge);
  t.mock.method(pal.merge, "rebaseOnto", (...args: Parameters<typeof pal.merge.rebaseOnto>) => {
    const result = rebase(...args);
    assert.notEqual(result.status, 0);
    repo.writeFile("shared.txt", "new editor work\n");
    return result;
  });
  const result = await repo.runSd(["pull"]);
  const journal = readCarryJournal(repoWorkspaceDir(repo.cwd), worktreeName(repo.cwd));
  assert.equal(result.status, 1, result.stdout || result.stderr);
  assert.equal(JSON.parse(result.stdout).detail?.code, "OWNERSHIP_RECOVERY_REQUIRED");
  assert.equal(repo.readFile("shared.txt"), "new editor work\n");
  assert.equal(journal?.files.find((file) => file.repoRel === "shared.txt")?.ours, Buffer.from(work).toString("base64"));
  assert.deepEqual(journal?.pending?.changelists[first], pending.changelists[first]);
  assert.deepEqual(journal?.pending?.changelists[second], pending.changelists[second]);
  assert.deepEqual(journal?.pending?.ownership, pending.ownership);
});

async function captured() {
  const repo = new TestRepo({ seed: [["shared.txt", base, "seed"]] });
  assert.equal((await repo.runSd(["stream", "create", "feature"])).status, 0);
  repo.writeFile("shared.txt", work);
  const first = await repo.newCl("first");
  assert.equal((await repo.runSd(["chunk", "-c", first, "shared.txt:2-2"])).status, 0);
  const second = await repo.newCl("second");
  assert.equal((await repo.runSd(["chunk", "-c", second, "shared.txt:6-6"])).status, 0);
  const workspaceDir = repoWorkspaceDir(repo.cwd);
  const wtName = worktreeName(repo.cwd);
  const pending = repo.readPending();
  writeCarryJournal(workspaceDir, wtName, [{
    repoRel: "shared.txt", cls: [first, second], action: "edit",
    base: Buffer.from(base).toString("base64"), ours: Buffer.from(work).toString("base64"),
  }]);
  return { repo, workspaceDir, wtName, pending, first, second };
}

test("pull restores captured split ownership after pending pruning before clearing carry custody", async () => {
  const { repo, workspaceDir, wtName, pending, first, second } = await captured();
  try {
    writeJsonAtomic(pendingPath(workspaceDir, wtName), {
      version: 3,
      changelists: { default: { ...pending.changelists.default, files: [] } },
    });
    repo.writeFile("shared.txt", base);
    const result = await repo.runSd(["pull"]);
    assert.equal(result.status, 0, result.stdout || result.stderr);
    const restored = parsePendingV3(repo.readPending());
    assert.deepEqual({
      work: repo.readFile("shared.txt"),
      first: restored.changelists[first],
      second: restored.changelists[second],
      owners: restored.ownership?.["//depot/shared.txt"],
    }, {
      work,
      first: pending.changelists[first],
      second: pending.changelists[second],
      owners: pending.ownership?.["//depot/shared.txt"],
    });
  } finally {
    repo.destroy();
  }
});

test("pull retains newer editor work and its carry authority instead of overwriting it", async () => {
  const { repo, workspaceDir, wtName } = await captured();
  try {
    repo.writeFile("shared.txt", "new editor work\n");
    const pendingFile = pendingPath(workspaceDir, wtName);
    const carryFile = carryJournalPath(workspaceDir, wtName);
    const pending = fs.readFileSync(pendingFile);
    const carry = fs.readFileSync(carryFile);
    const result = await repo.runSd(["pull"]);
    const response = JSON.parse(result.stdout);
    assert.equal(result.status, 1, result.stdout || result.stderr);
    assert.deepEqual({
      status: result.status,
      code: response.detail?.code,
      work: repo.readFile("shared.txt"),
      pending: fs.readFileSync(pendingFile),
      carry: fs.readFileSync(carryFile),
      journal: readCarryJournal(workspaceDir, wtName)?.version,
    }, {
      status: 1,
      code: "OWNERSHIP_RECOVERY_REQUIRED",
      work: "new editor work\n",
      pending,
      carry,
      journal: 2,
    });
  } finally {
    repo.destroy();
  }
});

for (const effect of ["work", "pending"] as const) {
      test(`pull resumes captured split ownership after a ${effect} write failure`, async (t) => {
        const { repo, workspaceDir, wtName, pending, first, second } = await captured();
        try {
          repo.writeFile("shared.txt", base);
          let failed = false;
          if (effect === "work") {
            const original = getHostFs().writeFileSync;
            t.mock.method(getHostFs(), "writeFileSync", (...args: Parameters<typeof original>) => {
              if (!failed && String(args[0]) === path.join(repo.cwd, "shared.txt")) {
                failed = true;
                throw new Error("injected carry work failure");
              }
              return original(...args);
            });
          } else {
            const original = getHostFs().renameSync;
            t.mock.method(getHostFs(), "renameSync", (...args: Parameters<typeof original>) => {
              if (!failed && String(args[1]) === pendingPath(workspaceDir, wtName) &&
                repo.readFile("shared.txt") === work) {
                failed = true;
                throw new Error("injected carry pending failure");
              }
              return original(...args);
            });
          }
          const interrupted = await repo.runSd(["pull"]);
          assert.equal(interrupted.status, effect === "work" ? 1 : 2, interrupted.stdout || interrupted.stderr);
          const authority = readCarryJournal(workspaceDir, wtName);
          assert.equal(authority?.transition?.command, "pull");
          const resumed = await repo.runSd(["pull"]);
          assert.equal(resumed.status, 0, resumed.stdout || resumed.stderr);
          const restored = repo.readPending();
          assert.deepEqual({
            failed, work: repo.readFile("shared.txt"),
            owners: [restored.changelists[first], restored.changelists[second]],
            checkpoint: restored.ownership?.["//depot/shared.txt"],
          }, {
            failed: true, work, owners: [pending.changelists[first], pending.changelists[second]],
            checkpoint: pending.ownership?.["//depot/shared.txt"],
          });
        } finally {
          repo.destroy();
        }
      });
    }

test("pull preserves newer pending metadata and the captured carry authority", async () => {
      const { repo, workspaceDir, wtName, pending, first } = await captured();
      try {
        repo.writeFile("shared.txt", base);
        pending.changelists[first]!.description = "newer assignment metadata";
        writeJsonAtomic(pendingPath(workspaceDir, wtName), pending);
        const authority = fs.readFileSync(carryJournalPath(workspaceDir, wtName));
        const result = await repo.runSd(["pull"]);
        assert.deepEqual({
          status: result.status, code: JSON.parse(result.stdout).detail?.code,
          work: repo.readFile("shared.txt"), pending: repo.readPending(),
          authority: fs.readFileSync(carryJournalPath(workspaceDir, wtName)),
        }, {
          status: 1, code: "OWNERSHIP_RECOVERY_REQUIRED", work: base, pending, authority,
    });
  } finally {
    repo.destroy();
  }
});
