import assert from "node:assert/strict";
import path from "node:path";
import { test } from "node:test";
import { SodaError } from "../../src/errors.js";
import { readRecords } from "../../src/journal/log.js";
import { journalDir } from "../../src/journal/paths.js";
import { fs, getHostFs, type HostFs } from "../../src/platform/hostFs.js";
import { acquireOperationLock, type OperationLockMode } from "../../src/platform/operationLock.js";
import { withUnsubmitGuard } from "../../src/workspace/carryJournal.js";
import { LOCK_STALE_MS } from "../../src/workspace/locks.js";
import { repoWorkspaceDir, unsubmitGuardDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

function signal() {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => { resolve = done; });
  return { promise, resolve };
}

async function duringIndependentGuard<T>(
  workspace: string,
  mode: OperationLockMode,
  action: () => Promise<T>,
): Promise<T> {
  const ready = signal();
  const finish = signal();
  const holder = withUnsubmitGuard(workspace, async () => {
    ready.resolve();
    await finish.promise;
  }, mode);
  try {
    await Promise.race([ready.promise, holder]);
    return await action();
  } finally {
    finish.resolve();
    await holder;
  }
}

function isBusy<TUnparsed>(error: TUnparsed): boolean {
  return error instanceof SodaError && error.code === "ELOCKED" && error.exitCode === 2;
}

test("unsubmit refuses an active ordinary operation through JSON and the journal", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    await repo.runSd(["opened"]);
    const workspace = repoWorkspaceDir(repo.cwd);
    const result = await duringIndependentGuard(workspace, "shared", () => repo.runSd(["unsubmit"]));
    assert.equal(result.status, 2);
    assert.match(result.stdout, /"ok":false,"command":"unsubmit"/);
    const end = readRecords(journalDir(workspace)).filter((record) => record.type === "end").at(-1);
    assert.ok(end?.type === "end");
    assert.equal(end.exitCode, 2);
    assert.match(JSON.stringify(end), /"code":"ELOCKED"/);
    assert.equal(
      await withUnsubmitGuard(workspace, async () => "exclusive after ordinary release"),
      "exclusive after ordinary release",
    );
  } finally {
    repo.destroy();
  }
});

test("exclusive unsubmit refuses repository and global commands with structured errors", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    await repo.runSd(["opened"]);
    fs.writeFileSync(path.join(repo.cwd, "a.txt"), "pending edit\n");
    const workspace = repoWorkspaceDir(repo.cwd);
    await duringIndependentGuard(workspace, "exclusive", async () => {
      for (const args of [["revert", "."], ["sidequest", "list"]]) {
        const result = await repo.runSd(args);
        assert.equal(result.status, 2, result.stdout || result.stderr);
        assert.match(result.stdout, /"ok":false/);
        const end = readRecords(journalDir(workspace)).filter((record) => record.type === "end").at(-1);
        assert.ok(end?.type === "end");
        assert.equal(end.exitCode, 2);
        assert.match(JSON.stringify(end), /"code":"ELOCKED"/);
      }
    });
    const restored = await repo.runSd(["revert", "."]);
    assert.equal(restored.status, 0, restored.stdout || restored.stderr);
  } finally {
    repo.destroy();
  }
});

test("repository removal and sidequest removal retain exclusive operation access", async () => {
  const repo = new TestRepo({ seed: [["a.txt", "base\n", "base"]] });
  try {
    const started = await repo.runSd(["sidequest", "start", "sibling", "-r", repo.home, "-s", "off"]);
    assert.equal(started.status, 0, started.stdout || started.stderr);
    const workspace = repoWorkspaceDir(repo.cwd);
    await duringIndependentGuard(workspace, "shared", async () => {
      for (const args of [["sidequest", "abandon", "sibling", "-f"], ["uninit"]]) {
        const result = await repo.runSd(args);
        assert.equal(result.status, 2, result.stdout || result.stderr);
        assert.match(result.stdout, /"ok":false/);
      }
    });
    const listed = await repo.runSd(["sidequest", "list"]);
    assert.equal(listed.status, 0, listed.stdout || listed.stderr);
    assert.match(listed.stdout, /"name":"sibling"/);
  } finally {
    repo.destroy();
  }
});

test("same-scope readers reenter and shared-to-exclusive upgrades fail explicitly", async () => {
  const repo = new TestRepo();
  try {
    const workspace = path.join(repo.cwd, ".sd");
    await withUnsubmitGuard(workspace, async () => {
      assert.equal(await withUnsubmitGuard(workspace, async () => "nested reader", "shared"), "nested reader");
      await assert.rejects(() => withUnsubmitGuard(workspace, async () => "writer"), isBusy);
    }, "shared");
    await withUnsubmitGuard(workspace, async () => {
      assert.equal(await withUnsubmitGuard(workspace, async () => "reader inside writer", "shared"), "reader inside writer");
    });
  } finally {
    repo.destroy();
  }
});

test("independent async readers own separate leases until each operation finishes", async () => {
  const repo = new TestRepo();
  try {
    const workspace = path.join(repo.cwd, ".sd");
    await duringIndependentGuard(workspace, "shared", async () => {
      await duringIndependentGuard(workspace, "shared", async () => {
        assert.equal(fs.readdirSync(path.join(unsubmitGuardDir(workspace), "readers")).length, 2);
        await assert.rejects(() => withUnsubmitGuard(workspace, async () => "writer"), isBusy);
      });
      assert.equal(fs.readdirSync(path.join(unsubmitGuardDir(workspace), "readers")).length, 1);
      await assert.rejects(() => withUnsubmitGuard(workspace, async () => "writer"), isBusy);
    });
    assert.equal(await withUnsubmitGuard(workspace, async () => "all readers released"), "all readers released");
  } finally {
    repo.destroy();
  }
});

test("nested worktree operations acquire each worktree lease and reenter their own lease", async () => {
  const repo = new TestRepo();
  try {
    const workspace = path.join(repo.cwd, ".sd");
    await withUnsubmitGuard(workspace, async () => {
      assert.equal(await withUnsubmitGuard(workspace, async () => "same worktree", "shared", "origin"), "same worktree");
      await withUnsubmitGuard(workspace, async () => {
        assert.equal(fs.readdirSync(path.join(unsubmitGuardDir(workspace), "readers")).length, 2);
        assert.equal(fs.readdirSync(path.join(unsubmitGuardDir(workspace), "worktrees")).length, 2);
      }, "shared", "sibling");
    }, "shared", "origin");
  } finally {
    repo.destroy();
  }
});

test("reader inspection errors refuse the writer and release partial ownership", async () => {
  const repo = new TestRepo();
  try {
    const workspace = path.join(repo.cwd, ".sd");
    const deniedFs: HostFs = Object.create(getHostFs(), {
      readdirSync: {
        value: () => { throw Object.assign(new Error("reader registry access denied"), { code: "EACCES" }); },
      },
    });
    await assert.rejects(
      () => acquireOperationLock(unsubmitGuardDir(workspace), "exclusive", deniedFs, LOCK_STALE_MS, (error) => { throw error; }),
      { code: "EACCES" },
    );
    assert.equal(await withUnsubmitGuard(workspace, async () => "writer after inspection failure"), "writer after inspection failure");
  } finally {
    repo.destroy();
  }
});
