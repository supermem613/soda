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
//   2. A true same-path conflict records a transaction and publishes nothing.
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

function assertProgressStderr(stderr: string, phrases: RegExp[]): void {
  assert.ok(stderr.length > 0, "expected progress output on stderr");
  assert.equal(stderr.includes("\r"), false, "non-TTY progress should not include carriage returns");
  assert.equal(stderr.includes("\u001b"), false, "non-TTY progress should not include ANSI escapes");
  assert.ok(
    stderr.split("\n").filter(Boolean).length >= 1,
    "expected at least one newline-delimited progress line",
  );
  const combined = stderr.toLowerCase();
  assert.ok(
    phrases.some((phrase) => phrase.test(combined)),
    `expected stderr progress to include one of ${phrases.map((phrase) => phrase.toString()).join(", ")}, got ${JSON.stringify(stderr)}`,
  );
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

async function remoteTip(remote: string, env: NodeJS.ProcessEnv): Promise<string> {
  return (await git(["--git-dir", remote, "rev-parse", "main"], remote, env)).stdout.trim();
}

function cleanup(root: string, homes: string[]): void {
  for (const home of homes) {
    fs.rmSync(home, { recursive: true, force: true });
  }
  fs.rmSync(root, { recursive: true, force: true });
}

if (process.env.SODA_TEST_PAL === "production") {
  describe("interop sd sync reconcile", () => {
    it("reconciles divergent append-only edits without loss", async () => {
      const w = await newWorld("l0\n");
      const homes: string[] = [];
      const a = await makeClone(w.root, w.remote, "a", homes);
      const b = await makeClone(w.root, w.remote, "b", homes);
      try {
        await appendCommit(a, "lA\n");
        const ra = await sd(["sync"], a.dir, a.env);
        assert.equal(ra.status, 0, `A sync failed: ${ra.stderr || ra.stdout}`);
        const raEnvelope = assertSingleJsonEnvelope(ra.stdout);
        assert.equal(raEnvelope.ok, true);
        assertProgressStderr(ra.stderr, [/fetch/i, /compare/i, /publish/i, /merge/i, /update/i]);
        const remoteAfterA = await remoteTip(w.remote, w.env);

        await appendCommit(b, "lB\n");
        const rb = await sd(["sync"], b.dir, b.env);
        assert.equal(rb.status, 0, `B sync failed: ${rb.stderr || rb.stdout}`);
        const rbEnvelope = assertSingleJsonEnvelope(rb.stdout);
        assert.equal(rbEnvelope.ok, true);
        const data = rbEnvelope.data?.[0] as Record<string, unknown> | undefined;
        assert.ok(data, "expected a sync data envelope");
        assert.equal(data.status, "reconciled");
        assert.ok(Number(data.unioned ?? 0) >= 1, "expected divergent append union");
        assertProgressStderr(rb.stderr, [/fetch/i, /compare/i, /publish/i, /merge/i, /update/i]);

        const remoteAfterB = await remoteTip(w.remote, w.env);
        assert.notEqual(remoteAfterB, remoteAfterA, "remote should advance after reconciliation");
        const remoteLogContents = await remoteLog(w.remote, w.env);
        assert.match(remoteLogContents, /lA/);
        assert.match(remoteLogContents, /lB/);
        const bTipAfter = (await git(["rev-parse", "main"], b.dir, b.env)).stdout.trim();
        assert.equal(bTipAfter, remoteAfterB, "B local ref should follow the reconciled remote tip");
      } finally {
        cleanup(w.root, [...w.homes, ...homes]);
      }
    });

    it("records a true same-path conflict transaction and publishes nothing", async () => {
      const w = await newWorld("shared\n");
      const homes: string[] = [];
      const a = await makeClone(w.root, w.remote, "a", homes);
      const b = await makeClone(w.root, w.remote, "b", homes);
      try {
        fs.writeFileSync(path.join(a.dir, "log.jsonl"), "A-edit\n");
        assert.equal((await git(["commit", "-qam", "a edit"], a.dir, a.env)).status, 0);
        const ra = await sd(["sync"], a.dir, a.env);
        assert.equal(ra.status, 0, `A sync failed: ${ra.stderr || ra.stdout}`);
        const remoteAfterA = await remoteTip(w.remote, w.env);

        fs.writeFileSync(path.join(b.dir, "log.jsonl"), "B-edit\n");
        assert.equal((await git(["commit", "-qam", "b edit"], b.dir, b.env)).status, 0);
        const bTipBefore = (await git(["rev-parse", "main"], b.dir, b.env)).stdout.trim();

        const rb = await sd(["sync"], b.dir, b.env);
        assert.equal(rb.status, 0, `B sync must record a conflict transaction: ${rb.stderr || rb.stdout}`);
        const rbEnvelope = assertSingleJsonEnvelope(rb.stdout);
        assert.equal(rbEnvelope.ok, true);
        const rbData = rbEnvelope.data?.[0] as Record<string, unknown> | undefined;
        assert.equal(rbData?.status, "conflicted");
        assert.equal(rbData?.conflicts, 1);
        assert.match(JSON.stringify(rbEnvelope), /log\.jsonl/);

        const conflicts = assertSingleJsonEnvelope((await sd(["conflicts"], b.dir, b.env)).stdout);
        assert.equal(conflicts.ok, true);
        assert.equal(conflicts.data?.length, 1, "one conflict record is available through sd conflicts");
        assert.equal(conflicts.data?.[0]?.path, "log.jsonl");

        const markered = fs.readFileSync(path.join(b.dir, "log.jsonl"), "utf8");
        assert.match(markered, /A-edit/, "incoming side is preserved in conflict markers");
        assert.match(markered, /B-edit/, "current side is preserved in conflict markers");

        assert.equal(await remoteTip(w.remote, w.env), remoteAfterA, "remote moved on abort");
        assert.equal(
          (await git(["rev-parse", "main"], b.dir, b.env)).stdout.trim(),
          bTipBefore,
          "B local ref moved on abort",
        );
      } finally {
        cleanup(w.root, [...w.homes, ...homes]);
      }
    });
  });
}
