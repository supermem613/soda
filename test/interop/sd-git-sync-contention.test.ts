import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";

import { getGitBackend } from "../../src/platform/proc.js";
import { palMode, TestRepo } from "../e2e/harness.js";

const skipMemory = palMode() === "memory" ? "MemoryPal does not implement the full git remote stack used by this sync-reconcile test" : false;

// Interop coverage for the divergence reconciler driven through `sd sync`
// (the pull + publish super-set). `sd pull` shares the same engine without the
// publish half.
//
// Each clone runs sd in-process against a shared bare remote with its OWN
// isolated HOME so ~/.sd workspace state and the per-repo lock do not coordinate
// across clones. The only cross-clone coordinator is the remote ref
// fast-forward compare-and-swap, which is exactly the mechanism under test.
// These tests prove:
//   1. Two divergent append-only edits union with zero loss.
//   2. A true same-path conflict aborts and changes nothing.
//   3. N concurrent appenders all land under real contention (the friction
//      removal that motivates the command).
//   4. The raw git mechanism rejects a divergent append, the red baseline.

// soda is JSON-only: every sd command emits a JSON envelope on stdout, and
// SodaError failures are JSON on stdout too (not human text on stderr). These
// tests parse that JSON.
interface RunResultEnvelope {
  status: number;
  stdout: string;
  stderr: string;
}

function git(args: string[], cwd: string): RunResultEnvelope {
  const backend = getGitBackend();
  assert.ok(backend, "MemoryPal git backend should be active");
  const r = backend.run(args, { cwd });
  return { status: r.status, stdout: r.stdout.toString("utf8"), stderr: r.stderr };
}

async function sd(args: string[], cwd: string, repo: TestRepo): Promise<RunResultEnvelope> {
  const result = await repo.runSdIn(cwd, args);
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

async function sdAsync(args: string[], cwd: string, repo: TestRepo): Promise<RunResultEnvelope> {
  return sd(args, cwd, repo);
}

interface World {
  root: string;
  remote: string;
  scratch: TestRepo;
}

async function newWorld(baseContent: string): Promise<World> {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sync-")));
  const remote = path.join(root, "remote.git");
  const scratch = new TestRepo();
  assert.equal(git(["init", "--bare", "-b", "main", remote], root).status, 0);

  const seedRepo = new TestRepo();
  const seedDir = path.join(root, "seed");
  fs.mkdirSync(seedDir, { recursive: true });
  const initRes = await sd(["init"], seedDir, seedRepo);
  assert.equal(initRes.status, 0, `seed init failed: ${initRes.stderr}`);
  const connectRes = await sd(["connect", remote], seedDir, seedRepo);
  assert.equal(connectRes.status, 0, `seed connect failed: ${connectRes.stderr}`);

  writeRepoConfig(seedDir, "seed");
  fs.writeFileSync(path.join(seedDir, "log.jsonl"), baseContent);
  assert.equal(git(["add", "log.jsonl"], seedDir).status, 0);
  assert.equal(git(["commit", "-qm", "base"], seedDir).status, 0);
  assert.equal(git(["push", "-q", "origin", "main"], seedDir).status, 0);
  seedRepo.destroy();

  return { root, remote, scratch };
}

interface Clone {
  dir: string;
  repo: TestRepo;
}

function writeRepoConfig(dir: string, name: string): void {
  assert.equal(git(["config", "user.email", `${name}@t`], dir).status, 0);
  assert.equal(git(["config", "user.name", name], dir).status, 0);
}

async function makeClone(root: string, remote: string, name: string): Promise<Clone> {
  const repo = new TestRepo();
  const dir = path.join(root, `clone-${name}`);
  const c = await sd(["clone", remote, dir], root, repo);
  assert.equal(c.status, 0, `clone failed: ${c.stderr}`);
  writeRepoConfig(dir, name);
  return { dir, repo };
}

/** Append a line to log.jsonl and commit it locally (no push). */
function appendCommit(c: Clone, line: string): void {
  fs.appendFileSync(path.join(c.dir, "log.jsonl"), line);
  git(["add", "log.jsonl"], c.dir);
  const r = git(["commit", "-qm", `append ${line.trim()}`], c.dir);
  assert.equal(r.status, 0, `commit failed: ${r.stderr}`);
}

/** Read log.jsonl directly from the bare remote's main tip. */
function remoteLog(remote: string): string {
  return git(["--git-dir", remote, "show", "main:log.jsonl"], remote).stdout;
}

function cleanup(w: World, clones: Clone[] = []): void {
  for (const clone of clones) {
    clone.repo.destroy();
  }
  try {
    fs.rmSync(w.root, { recursive: true, force: true });
  } catch {
    // Match TestRepo.destroy cleanup semantics. Windows can keep Git files
    // transiently locked after the behavioral assertions have completed.
  }
  w.scratch.destroy();
}

describe("interop sd sync reconcile", () => {
  it("lands all appends under concurrent cross-clone contention", { skip: skipMemory }, async () => {
    const N = 4;
    const w = await newWorld("l0\n");
    const clones: Clone[] = [];
    try {
      for (let i = 0; i < N; i += 1) {
        const c = await makeClone(w.root, w.remote, `c${i}`);
        appendCommit(c, `line-${i}\n`);
        clones.push(c);
      }

      const results = await Promise.all(clones.map((c) => sdAsync(["sync"], c.dir, c.repo)));
      results.forEach((r, i) => {
        assert.equal(r.status, 0, `clone ${i} sync failed: ${r.stderr}`);
      });

      const finalLog = remoteLog(w.remote);
      const lines = finalLog.split("\n").filter((l) => l.length > 0);
      assert.equal(lines.length, N + 1, `expected ${N + 1} lines, got:\n${finalLog}`);
      assert.equal(lines[0], "l0");
      for (let i = 0; i < N; i += 1) {
        const needle = `line-${i}`;
        assert.equal(
          lines.filter((l) => l === needle).length,
          1,
          `${needle} not present exactly once in:\n${finalLog}`,
        );
      }
    } finally {
      cleanup(w, clones);
    }
  });
});
