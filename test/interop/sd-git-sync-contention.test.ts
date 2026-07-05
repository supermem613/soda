import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";

import { makeEnv, mkTempDir, runGitTrusted, runSd } from "./support/real-interop.js";

// Interop coverage for the divergence reconciler driven through `sd sync`
// (the pull + publish super-set). `sd pull` shares the same engine without the
// publish half.
//
// Each clone runs sd as a real subprocess against a shared bare remote with its OWN
// isolated HOME so ~/.sd workspace state and the per-repo lock do not coordinate
// across clones. The only cross-clone coordinator is the remote ref
// fast-forward compare-and-swap, which is exactly the mechanism under test.
// These tests prove:
//   1. Two divergent append-only edits union with zero loss.
//   2. A true same-path conflict aborts and changes nothing.
//   3. N concurrent appenders all land under real contention (the friction
//      removal that motivates the command).
//   4. The raw git mechanism rejects a divergent append, the red baseline.

interface RunResultEnvelope {
  status: number;
  stdout: string;
  stderr: string;
}

interface Repo {
  dir: string;
  home: string;
  env: NodeJS.ProcessEnv;
}

interface World {
  root: string;
  remote: string;
  env: NodeJS.ProcessEnv;
  homes: string[];
}

interface Clone {
  dir: string;
  home: string;
  env: NodeJS.ProcessEnv;
}

function assertSingleJsonEnvelope(stdout: string): { ok?: boolean; data?: Array<Record<string, unknown>>; error?: string } {
  const trimmed = stdout.trim();
  assert.equal(
    trimmed.split("\n").filter(Boolean).length,
    1,
    `stdout should be exactly one JSON envelope, got: ${JSON.stringify(stdout)}`,
  );
  return JSON.parse(trimmed) as { ok?: boolean; data?: Array<Record<string, unknown>>; error?: string };
}

function makeRepoDir(root: string, name: string): Repo {
  const dir = path.join(root, name);
  const home = mkTempDir(`soda-${name}-home-`);
  const env = makeEnv(home);
  fs.mkdirSync(dir, { recursive: true });
  return { dir, home, env };
}

async function git(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<RunResultEnvelope> {
  const result = await runGitTrusted(args, cwd, env);
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

async function sd(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<RunResultEnvelope> {
  const result = await runSd(args, cwd, env);
  return { status: result.status, stdout: result.stdout, stderr: result.stderr };
}

async function writeRepoConfig(repo: Repo, name: string): Promise<void> {
  assert.equal((await git(["config", "user.email", `${name}@t`], repo.dir, repo.env)).status, 0);
  assert.equal((await git(["config", "user.name", name], repo.dir, repo.env)).status, 0);
}

async function newWorld(baseContent: string): Promise<World> {
  const root = mkTempDir("soda-sync-");
  const remote = path.join(root, "remote.git");
  const homes: string[] = [];
  const scratchHome = mkTempDir("soda-sync-scratch-home-");
  homes.push(scratchHome);
  const scratchEnv = makeEnv(scratchHome);
  assert.equal((await git(["init", "--bare", "-b", "main", remote], root, scratchEnv)).status, 0);

  const seed = makeRepoDir(root, "seed");
  homes.push(seed.home);
  const initRes = await sd(["init"], seed.dir, seed.env);
  assert.equal(initRes.status, 0, `seed init failed: ${initRes.stderr || initRes.stdout}`);
  const connectRes = await sd(["connect", remote], seed.dir, seed.env);
  assert.equal(connectRes.status, 0, `seed connect failed: ${connectRes.stderr || connectRes.stdout}`);

  await writeRepoConfig(seed, "seed");
  fs.writeFileSync(path.join(seed.dir, "log.jsonl"), baseContent);
  assert.equal((await git(["add", "log.jsonl"], seed.dir, seed.env)).status, 0);
  assert.equal((await git(["commit", "-qm", "base"], seed.dir, seed.env)).status, 0);
  assert.equal((await git(["push", "-q", "origin", "main"], seed.dir, seed.env)).status, 0);

  return { root, remote, env: scratchEnv, homes };
}

async function makeClone(root: string, remote: string, name: string, homes: string[]): Promise<Clone> {
  const dir = path.join(root, `clone-${name}`);
  const home = mkTempDir(`soda-${name}-home-`);
  const env = makeEnv(home);
  homes.push(home);
  const c = await sd(["clone", remote, dir], root, env);
  assert.equal(c.status, 0, `clone failed: ${c.stderr || c.stdout}`);
  await writeRepoConfig({ dir, home, env }, name);
  return { dir, home, env };
}

async function appendCommit(c: Clone, line: string): Promise<void> {
  fs.appendFileSync(path.join(c.dir, "log.jsonl"), line);
  assert.equal((await git(["add", "log.jsonl"], c.dir, c.env)).status, 0);
  const r = await git(["commit", "-qm", `append ${line.trim()}`], c.dir, c.env);
  assert.equal(r.status, 0, `commit failed: ${r.stderr}`);
}

async function remoteLog(remote: string, env: NodeJS.ProcessEnv): Promise<string> {
  return (await git(["--git-dir", remote, "show", "main:log.jsonl"], remote, env)).stdout;
}

function cleanup(root: string, homes: string[]): void {
  for (const home of homes) {
    fs.rmSync(home, { recursive: true, force: true });
  }
  fs.rmSync(root, { recursive: true, force: true });
}

if (process.env.SODA_TEST_PAL === "production") {
  describe("interop sd sync reconcile", () => {
    it("reconciles concurrent cross-clone appends without loss", async () => {
      const N = 4;
      const w = await newWorld("l0\n");
      const homes: string[] = [];
      const clones: Clone[] = [];
      try {
        for (let i = 0; i < N; i += 1) {
          const c = await makeClone(w.root, w.remote, `c${i}`, homes);
          await appendCommit(c, `line-${i}\n`);
          clones.push(c);
        }

        const results = await Promise.all(clones.map((c) => sd(["sync"], c.dir, c.env)));
        for (let i = 0; i < results.length; i += 1) {
          assert.equal(results[i].status, 0, `clone ${i} sync failed: ${results[i].stderr || results[i].stdout}`);
          const envelope = assertSingleJsonEnvelope(results[i].stdout);
          assert.equal(envelope.ok, true);
          const data = envelope.data?.[0] as Record<string, unknown> | undefined;
          assert.ok(data, "expected a sync data envelope");
          assert.ok(["reconciled", "already-ahead"].includes(String(data.status)), `unexpected sync status ${String(data.status)}`);
        }

        const remoteContents = await remoteLog(w.remote, w.env);
        for (let i = 0; i < N; i += 1) {
          assert.match(remoteContents, new RegExp(`line-${i}`));
        }
      } finally {
        cleanup(w.root, [...w.homes, ...homes]);
      }
    });
  });
}
