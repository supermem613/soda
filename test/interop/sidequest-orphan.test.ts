// Sidequest orphaning — the executable spec for a finish/abandon whose worktree
// directory cannot be physically removed (e.g. a Windows process whose cwd is
// pinned inside it). The fold must still commit, the registry entry must become
// terminal `orphaned` rather than rolling back, and a retried finish must never
// double-merge the work.
//
// This is a REAL-filesystem interop test. It drives the built sd binary as a
// subprocess against real git worktrees and reads the real `~/.sd` registry on
// disk. It deliberately does NOT import the e2e harness: that harness forces the
// in-memory PAL (memfs + a memory git backend) on every test to catch accidental
// real-disk use, and an unremovable-husk repro needs real OS semantics the memory
// PAL cannot provide. Running the real product this way lets it fall back to real
// node:fs and real git, so no product change is needed.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { Worker } from "node:worker_threads";

const cliPath = fileURLToPath(new URL("../../dist/cli.js", import.meta.url));

// Only meaningful on the production PAL (real subprocess + real disk) with a
// built dist. The husk is only unremovable where a process cwd pins its
// directory: that is Windows semantics. On POSIX a cwd does not block rmdir, so
// the pinned-dir scenarios are Windows-only.
const onProduction = process.env.SODA_TEST_PAL === "production";
const skipDist = !onProduction || !fs.existsSync(cliPath);
const skipAll = skipDist || process.platform !== "win32";

interface RunResult {
  status: number;
  stdout: string;
  stderr: string;
}

function makeEnv(home: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    HOME: home,
    USERPROFILE: home,
    LOCALAPPDATA: path.join(home, "AppData", "Local"),
    // Force git to ignore the developer's global config so per-user hooks,
    // signing keys, or templateDir do not leak in.
    GIT_CONFIG_GLOBAL: path.join(home, ".gitconfig-empty"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
  };
}

function mkTempDir(prefix: string): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
}

// Run a real subprocess off the test thread via a Worker so spawnSync never
// blocks the node:test reporter. Mirrors repo-bootstrap-production.test.ts.
function runProcess(command: string, args: readonly string[], cwd: string, env: NodeJS.ProcessEnv): Promise<RunResult> {
  return new Promise((resolve, reject) => {
    let settled = false;
    const worker = new Worker(
      String.raw`
        const { parentPort, workerData } = require("node:worker_threads");
        const { spawnSync } = require("node:child_process");

        const { command, args, cwd, env } = workerData;
        const result = spawnSync(command, args, {
          cwd,
          env,
          encoding: "utf8",
        });

        parentPort.postMessage({
          status: result.status ?? -1,
          stdout: result.stdout ?? "",
          stderr: result.stderr ?? "",
        });
      `,
      {
        eval: true,
        execArgv: [],
        workerData: { command, args, cwd, env },
      },
    );

    worker.on("message", (message) => {
      if (settled) {
        return;
      }
      settled = true;
      void worker.terminate();
      resolve(message as RunResult);
    });

    worker.on("error", (error) => {
      if (settled) {
        return;
      }
      settled = true;
      void worker.terminate();
      reject(error);
    });

    worker.on("exit", (code) => {
      if (!settled && code !== 0) {
        settled = true;
        reject(new Error(`worker exited with code ${code}`));
      }
    });
  });
}

function runGit(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<RunResult> {
  return runProcess("git", args, cwd, env);
}

function runSd(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<RunResult> {
  return runProcess(process.execPath, [cliPath, ...args], cwd, env);
}

interface Fixture {
  /** Temp parent that holds the repo and the sidequest worktree root. */
  root: string;
  /** Sandboxed HOME; `~/.sd/sidequests.json` lives here. */
  home: string;
  /** The seeded git repo the sidequests originate from. */
  repoDir: string;
  /** Directory passed to `--root` so sidequest worktrees land in a known place. */
  sqRoot: string;
  env: NodeJS.ProcessEnv;
}

/** Build a real git repo (one `v1` commit on `main`) with a sandboxed HOME. */
async function setupRepo(): Promise<Fixture> {
  const root = mkTempDir("soda-sq-orphan-");
  const home = mkTempDir("soda-sq-orphan-home-");
  const env = makeEnv(home);
  const repoDir = path.join(root, "repo");
  const sqRoot = path.join(root, "sidequests");
  fs.mkdirSync(repoDir, { recursive: true });

  assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "git init");
  assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0, "git config name");
  assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0, "git config email");
  assert.equal((await runGit(["config", "core.autocrlf", "false"], repoDir, env)).status, 0, "git config autocrlf");
  fs.writeFileSync(path.join(repoDir, "app.txt"), "v1\n");
  assert.equal((await runGit(["add", "app.txt"], repoDir, env)).status, 0, "git add");
  assert.equal((await runGit(["commit", "-m", "c1"], repoDir, env)).status, 0, "git commit");

  return { root, home, repoDir, sqRoot, env };
}

function cleanup(fx: Fixture): void {
  fs.rmSync(fx.root, { recursive: true, force: true });
  fs.rmSync(fx.home, { recursive: true, force: true });
}

/** Path of the global sidequest registry JSON (`~/.sd/sidequests.json`). */
function registryPath(home: string): string {
  return path.join(home, ".sd", "sidequests.json");
}

/** Read the global sidequest registry JSON. */
function readRegistry(home: string): {
  version: number;
  sidequests: Record<string, { name: string; path: string; state: string; mergedCommit?: string | null }>;
} {
  return JSON.parse(fs.readFileSync(registryPath(home), "utf8"));
}

/** Flip a registry entry to the terminal `orphaned` state, simulating a husk a prior finish/abandon left behind. */
function markOrphaned(home: string, name: string): void {
  const p = registryPath(home);
  const reg = readRegistry(home);
  reg.sidequests[name].state = "orphaned";
  fs.writeFileSync(p, JSON.stringify(reg, null, 2) + "\n");
}

/** Pin `dir` as the current process cwd so removal is blocked on Windows. */
function pinCwd(dir: string): () => void {
  const previous = process.cwd();
  process.chdir(dir);
  return () => {
    process.chdir(previous);
  };
}

function stopPinnedCwd(unpin: (() => void) | undefined): void {
  unpin?.();
}

describe("sd sidequest — orphaning when the worktree dir cannot be removed", () => {
  it("folds the work and marks the sidequest orphaned (no rollback) when its dir is pinned, and refuses a double-merge", { skip: skipAll }, async () => {
    const fx = await setupRepo();
    const { repoDir, sqRoot, env } = fx;
    let unpin: (() => void) | undefined;
    try {
      const mainBefore = (await runGit(["rev-parse", "HEAD"], repoDir, env)).stdout.trim();

      const start = await runSd(["sidequest", "start", "feat", "--root", sqRoot], repoDir, env);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "v2\n");
      assert.equal((await runSd(["submit", "-d", "feat work"], sqPath, env)).status, 0, "submit in sidequest");
      const featTip = (await runGit(["rev-parse", "refs/sd/streams/feat"], repoDir, env)).stdout.trim();

      // Pin the sidequest dir so `git worktree remove` cannot rmdir it.
      unpin = pinCwd(sqPath);

      const finish = await runSd(["sidequest", "finish", "feat"], repoDir, env);
      assert.equal(finish.status, 0, `finish must succeed even when the dir is pinned: ${finish.stderr || finish.stdout}`);
      const fin = JSON.parse(finish.stdout).data[0] as { status: string; pruned: boolean };
      assert.equal(fin.status, "finished", "finish reports finished");
      assert.equal(fin.pruned, false, "the pinned dir was not pruned");

      // The fold is committed and irreversible.
      const mainAfter = (await runGit(["rev-parse", "HEAD"], repoDir, env)).stdout.trim();
      assert.notEqual(mainAfter, mainBefore, "finish advanced main even though the dir is pinned");
      const parents = (await runGit(["rev-list", "--parents", "-n", "1", mainAfter], repoDir, env)).stdout.trim().split(/\s+/).slice(1);
      assert.ok(parents.includes(mainBefore) && parents.includes(featTip), "the merge has both tips as parents");
      assert.equal((await runGit(["show", `${mainAfter}:app.txt`], repoDir, env)).stdout, "v2\n", "the sidequest change is folded into main");

      // The stream ref is gone (work is folded; it is NOT rolled back).
      assert.notEqual(
        (await runGit(["rev-parse", "--verify", "--quiet", "refs/sd/streams/feat"], repoDir, env)).status,
        0,
        "the sidequest stream ref is deleted, not rolled back",
      );

      // The entry is terminal `orphaned` with the merge commit recorded.
      const list = JSON.parse((await runSd(["sidequest", "list"], repoDir, env)).stdout) as {
        data: Array<{ name?: string; state?: string; mergedCommit?: string | null }>;
      };
      const entry = list.data.find((d) => d.name === "feat");
      assert.ok(entry, "the orphaned sidequest is still registered");
      assert.equal(entry!.state, "orphaned", "the sidequest is marked orphaned");
      assert.equal(entry!.mergedCommit, mainAfter, "the orphaned entry records the merge commit");

      // A retried finish must NOT double-merge: main is unchanged and it refuses.
      const retry = await runSd(["sidequest", "finish", "feat"], repoDir, env);
      assert.notEqual(retry.status, 0, "a retried finish on an orphaned sidequest is refused");
      assert.equal((await runGit(["rev-parse", "HEAD"], repoDir, env)).stdout.trim(), mainAfter, "the retried finish did not advance main again");
    } finally {
      stopPinnedCwd(unpin);
      cleanup(fx);
    }
  });

  it("reclaims an orphaned husk in this workspace's registry on the next sidequest start", { skip: skipDist }, async () => {
    const fx = await setupRepo();
    const { repoDir, home, sqRoot, env } = fx;
    try {
      const start = await runSd(["sidequest", "start", "ghost", "--root", sqRoot], repoDir, env);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const ghostPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      assert.ok(fs.existsSync(ghostPath), "the husk dir exists before the sweep");

      // Simulate the husk a prior finish/abandon left behind: a terminal orphan.
      markOrphaned(home, "ghost");

      // Starting any sidequest sweeps this workspace's orphaned entries first.
      const fresh = await runSd(["sidequest", "start", "fresh", "--root", sqRoot], repoDir, env);
      assert.equal(fresh.status, 0, `start should not fail because of an orphan: ${fresh.stderr || fresh.stdout}`);

      assert.ok(!fs.existsSync(ghostPath), "the orphaned husk dir is reclaimed");
      const reg = readRegistry(home);
      assert.equal(reg.sidequests.ghost, undefined, "the orphaned entry is dropped from the registry");
      assert.ok(reg.sidequests.fresh, "the new sidequest is registered");
    } finally {
      cleanup(fx);
    }
  });

  it("never fails start when an orphaned husk is still pinned and cannot be reclaimed", { skip: skipAll }, async () => {
    const fx = await setupRepo();
    const { repoDir, home, sqRoot, env } = fx;
    let unpin: (() => void) | undefined;
    try {
      const start = await runSd(["sidequest", "start", "ghost", "--root", sqRoot], repoDir, env);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const ghostPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;
      markOrphaned(home, "ghost");
      unpin = pinCwd(ghostPath);

      const fresh = await runSd(["sidequest", "start", "fresh", "--root", sqRoot], repoDir, env);
      assert.equal(fresh.status, 0, "start succeeds even though the orphaned husk is still pinned");
      assert.ok(fs.existsSync(ghostPath), "the still-pinned husk is left in place");
      const reg = readRegistry(home);
      assert.equal(reg.sidequests.ghost?.state, "orphaned", "the unreclaimed orphan is retained");
      assert.ok(reg.sidequests.fresh, "the new sidequest is registered");
    } finally {
      stopPinnedCwd(unpin);
      cleanup(fx);
    }
  });

  it("renders the orphaned state and its mergedCommit in the sidequest list", { skip: skipDist }, async () => {
    const fx = await setupRepo();
    const { repoDir, home, sqRoot, env } = fx;
    try {
      const start = await runSd(["sidequest", "start", "ghost", "--root", sqRoot], repoDir, env);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);

      // Simulate the husk a successful finish-but-unremovable-dir left behind:
      // a merged orphan that records the commit it folded into.
      const merged = (await runGit(["rev-parse", "HEAD"], repoDir, env)).stdout.trim();
      const p = registryPath(home);
      const reg = readRegistry(home);
      reg.sidequests.ghost.state = "orphaned";
      reg.sidequests.ghost.mergedCommit = merged;
      fs.writeFileSync(p, JSON.stringify(reg, null, 2) + "\n");

      const list = await runSd(["sidequest"], repoDir, env);
      assert.equal(list.status, 0, `list failed: ${list.stderr || list.stdout}`);
      const rec = (JSON.parse(list.stdout) as { data: Array<{ name: string; state: string; mergedCommit: string | null }> }).data.find(
        (d) => d.name === "ghost",
      );
      assert.ok(rec, "the orphaned sidequest appears in the list");
      assert.equal(rec!.state, "orphaned", "the list renders the orphaned state");
      assert.equal(rec!.mergedCommit, merged, "the list renders the mergedCommit of the merged husk");
    } finally {
      cleanup(fx);
    }
  });
});
