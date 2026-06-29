// Sidequest orphaning — the executable spec for a finish/abandon whose worktree
// directory cannot be physically removed (e.g. a Windows process whose cwd is
// pinned inside it). The fold must still commit, the registry entry must become
// terminal `orphaned` rather than rolling back, and a retried finish must never
// double-merge the work.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawn, type ChildProcess } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { TestRepo, distAvailable } from "../harness.js";

// The husk is only unremovable where a process cwd pins its directory: that is
// Windows semantics. On POSIX a cwd does not block rmdir, so the dir would be
// removed and the entry pruned normally. This faithful repro is Windows-only.
const skipAll = !distAvailable() || process.platform !== "win32";
const skipDist = !distAvailable();

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-orphan-")));
}

/** Read the global sidequest registry JSON (`~/.sd/sidequests.json`). */
function readRegistry(r: TestRepo): { version: number; sidequests: Record<string, { name: string; path: string; state: string }> } {
  return JSON.parse(fs.readFileSync(path.join(r.home, ".sd", "sidequests.json"), "utf8"));
}

/** Flip a registry entry to the terminal `orphaned` state, simulating a husk a prior finish/abandon left behind. */
function markOrphaned(r: TestRepo, name: string): void {
  const p = path.join(r.home, ".sd", "sidequests.json");
  const reg = JSON.parse(fs.readFileSync(p, "utf8"));
  reg.sidequests[name].state = "orphaned";
  fs.writeFileSync(p, JSON.stringify(reg, null, 2) + "\n");
}

/** Spawn a long-lived process whose cwd pins `dir`, and resolve once it is up. */
function pinCwd(dir: string): Promise<ChildProcess> {
  const child = spawn(process.execPath, ["-e", "process.stdout.write('ready\\n');setInterval(()=>{},1000)"], {
    cwd: dir,
    stdio: ["ignore", "pipe", "ignore"],
  });
  return new Promise((resolve, reject) => {
    child.stdout!.on("data", (b: Buffer) => {
      if (b.toString().includes("ready")) {
        resolve(child);
      }
    });
    child.on("error", reject);
  });
}

async function releasePin(pin: ChildProcess | undefined): Promise<void> {
  if (!pin || pin.exitCode !== null || pin.signalCode !== null) {
    return;
  }
  const closed = new Promise<void>((resolve) => {
    pin.once("close", () => resolve());
  });
  pin.kill();
  await closed;
}

describe("sd sidequest — orphaning when the worktree dir cannot be removed", () => {
  it("folds the work and marks the sidequest orphaned (no rollback) when its dir is pinned, and refuses a double-merge", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    let pin: ChildProcess | undefined;
    try {
      const mainBefore = r.runGit(["rev-parse", "HEAD"]).stdout.trim();

      const start = await r.runSd(["sidequest", "start", "feat", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "v2\n");
      assert.equal((await r.runSdIn(sqPath, ["submit", "-d", "feat work"])).status, 0, "submit in sidequest");
      const featTip = r.runGit(["rev-parse", "refs/sd/streams/feat"]).stdout.trim();

      // Pin the sidequest dir so `git worktree remove` cannot rmdir it.
      pin = await pinCwd(sqPath);

      const finish = await r.runSd(["sidequest", "finish", "feat"]);
      assert.equal(finish.status, 0, `finish must succeed even when the dir is pinned: ${finish.stderr || finish.stdout}`);
      const fin = JSON.parse(finish.stdout).data[0] as { status: string; pruned: boolean };
      assert.equal(fin.status, "finished", "finish reports finished");
      assert.equal(fin.pruned, false, "the pinned dir was not pruned");

      // The fold is committed and irreversible.
      const mainAfter = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      assert.notEqual(mainAfter, mainBefore, "finish advanced main even though the dir is pinned");
      const parents = r.runGit(["rev-list", "--parents", "-n", "1", mainAfter]).stdout.trim().split(/\s+/).slice(1);
      assert.ok(parents.includes(mainBefore) && parents.includes(featTip), "the merge has both tips as parents");
      assert.equal(r.runGit(["show", `${mainAfter}:app.txt`]).stdout, "v2\n", "the sidequest change is folded into main");

      // The stream ref is gone (work is folded; it is NOT rolled back).
      assert.notEqual(
        r.runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/feat"]).status,
        0,
        "the sidequest stream ref is deleted, not rolled back",
      );

      // The entry is terminal `orphaned` with the merge commit recorded.
      const list = JSON.parse((await r.runSd(["sidequest", "list"])).stdout) as {
        data: Array<{ name?: string; state?: string; mergedCommit?: string | null }>;
      };
      const entry = list.data.find((d) => d.name === "feat");
      assert.ok(entry, "the orphaned sidequest is still registered");
      assert.equal(entry!.state, "orphaned", "the sidequest is marked orphaned");
      assert.equal(entry!.mergedCommit, mainAfter, "the orphaned entry records the merge commit");

      // A retried finish must NOT double-merge: main is unchanged and it refuses.
      const retry = await r.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(retry.status, 0, "a retried finish on an orphaned sidequest is refused");
      assert.equal(r.runGit(["rev-parse", "HEAD"]).stdout.trim(), mainAfter, "the retried finish did not advance main again");
    } finally {
      await releasePin(pin);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("reclaims an orphaned husk in this workspace's registry on the next sidequest start", { skip: skipDist }, async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "ghost", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const ghostPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      assert.ok(fs.existsSync(ghostPath), "the husk dir exists before the sweep");

      // Simulate the husk a prior finish/abandon left behind: a terminal orphan.
      markOrphaned(r, "ghost");

      // Starting any sidequest sweeps this workspace's orphaned entries first.
      const fresh = await r.runSd(["sidequest", "start", "fresh", "--root", root]);
      assert.equal(fresh.status, 0, `start should not fail because of an orphan: ${fresh.stderr || fresh.stdout}`);

      assert.ok(!fs.existsSync(ghostPath), "the orphaned husk dir is reclaimed");
      const reg = readRegistry(r);
      assert.equal(reg.sidequests.ghost, undefined, "the orphaned entry is dropped from the registry");
      assert.ok(reg.sidequests.fresh, "the new sidequest is registered");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("never fails start when an orphaned husk is still pinned and cannot be reclaimed", { skip: skipAll }, async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    let pin: ChildProcess | undefined;
    try {
      const start = await r.runSd(["sidequest", "start", "ghost", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const ghostPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      markOrphaned(r, "ghost");
      pin = await pinCwd(ghostPath);

      const fresh = await r.runSd(["sidequest", "start", "fresh", "--root", root]);
      assert.equal(fresh.status, 0, "start succeeds even though the orphaned husk is still pinned");
      assert.ok(fs.existsSync(ghostPath), "the still-pinned husk is left in place");
      const reg = readRegistry(r);
      assert.equal(reg.sidequests.ghost?.state, "orphaned", "the unreclaimed orphan is retained");
      assert.ok(reg.sidequests.fresh, "the new sidequest is registered");
    } finally {
      await releasePin(pin);
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("renders the orphaned state and its mergedCommit in the sidequest list", { skip: skipDist }, async () => {
    const r = new TestRepo({ seed: [["app.txt", "v1\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await r.runSd(["sidequest", "start", "ghost", "--root", root]);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

      // Simulate the husk a successful finish-but-unremovable-dir left behind:
      // a merged orphan that records the commit it folded into.
      const merged = r.runGit(["rev-parse", "HEAD"]).stdout.trim();
      const p = path.join(r.home, ".sd", "sidequests.json");
      const reg = JSON.parse(fs.readFileSync(p, "utf8"));
      reg.sidequests.ghost.state = "orphaned";
      reg.sidequests.ghost.mergedCommit = merged;
      fs.writeFileSync(p, JSON.stringify(reg, null, 2) + "\n");

      const list = await r.runSd(["sidequest"]);
      assert.equal(list.status, 0, `list failed: ${list.stderr || list.stdout}`);
      const rec = (JSON.parse(list.stdout) as { data: Array<{ name: string; state: string; mergedCommit: string | null }> }).data.find(
        (d) => d.name === "ghost",
      );
      assert.ok(rec, "the orphaned sidequest appears in the list");
      assert.equal(rec!.state, "orphaned", "the list renders the orphaned state");
      assert.equal(rec!.mergedCommit, merged, "the list renders the mergedCommit of the merged husk");
    } finally {
      r.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
