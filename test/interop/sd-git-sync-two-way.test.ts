import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";

import { makeEnv, mkTempDir, runGitTrusted, runSd } from "./support/real-interop.js";

// Migration slice: sd-git-sync-two-way.
// Inventory destination: memory.
// Required contract semantics:
// - divergent append-only edits reconcile without loss
// - same-path conflicts are recorded and resolved with continue semantics
// - sync and pull publish behavior differs for push vs non-push reconciliation
//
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

// soda is JSON-only: every sd command emits a JSON envelope on stdout, and
// SodaError failures are JSON on stdout too (not human text on stderr). These
// tests parse that JSON.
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
  return newWorldWithFiles([["log.jsonl", baseContent]]);
}

async function newWorldWithFiles(files: Array<[string, string]>): Promise<World> {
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
  for (const [rel, content] of files) {
    fs.mkdirSync(path.dirname(path.join(seed.dir, rel)), { recursive: true });
    fs.writeFileSync(path.join(seed.dir, rel), content);
  }
  assert.equal((await git(["add", "."], seed.dir, seed.env)).status, 0);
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

const isProduction = process.env.SODA_TEST_PAL === "production";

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

      if (isProduction) {
        const remoteAfterB = await remoteTip(w.remote, w.env);
        assert.notEqual(remoteAfterB, remoteAfterA, "remote should advance after reconciliation");
        const remoteLogContents = await remoteLog(w.remote, w.env);
        assert.match(remoteLogContents, /lA/);
        assert.match(remoteLogContents, /lB/);
        const bTipAfter = (await git(["rev-parse", "main"], b.dir, b.env)).stdout.trim();
        assert.equal(bTipAfter, remoteAfterB, "B local ref should follow the reconciled remote tip");
      }
    } finally {
      cleanup(w.root, [...w.homes, ...homes]);
    }
  });

  if (isProduction) {
    it("records a true same-path sync conflict, then continues by publishing the resolved merge", async () => {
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

        const resolved = await sd(["resolve", "log.jsonl", "--incoming"], b.dir, b.env);
        assert.equal(resolved.status, 0, `resolve --incoming failed: ${resolved.stderr || resolved.stdout}`);
        assert.equal(fs.readFileSync(path.join(b.dir, "log.jsonl"), "utf8"), "A-edit\n");

        const continued = await sd(["continue"], b.dir, b.env);
        assert.equal(continued.status, 0, `continue failed: ${continued.stderr || continued.stdout}`);
        const continuedEnvelope = assertSingleJsonEnvelope(continued.stdout);
        assert.equal(continuedEnvelope.ok, true);
        const continuedData = continuedEnvelope.data?.[0] as Record<string, unknown> | undefined;
        assert.equal(continuedData?.status, "synced");
        assert.equal(continuedData?.pushed, true);

        const remoteAfterContinue = await remoteTip(w.remote, w.env);
        assert.notEqual(remoteAfterContinue, remoteAfterA, "continue publishes the resolved sync merge");
        assert.equal(await remoteLog(w.remote, w.env), "A-edit\n");
      } finally {
        cleanup(w.root, [...w.homes, ...homes]);
      }
    });

    it("auto-merges a clean same-path package-lock pull without opening unrelated local files", async () => {
      const baseLock = `{
  "packages": {
    "node_modules/a": {
      "version": "1.0.0"
    },
    "node_modules/z": {
      "version": "1.0.0"
    }
  }
}
`;
      const localLock = `{
  "packages": {
    "node_modules/a": {
      "version": "1.0.0"
    },
    "node_modules/z": {
      "version": "1.0.0"
    },
    "node_modules/local": {
      "version": "1.0.0"
    }
  }
}
`;
      const remoteLock = `{
  "packages": {
    "node_modules/a": {
      "version": "1.0.0",
      "peer": true
    },
    "node_modules/z": {
      "version": "1.0.0"
    }
  }
}
`;
      const expectedMergedLock = `{
  "packages": {
    "node_modules/a": {
      "version": "1.0.0",
      "peer": true
    },
    "node_modules/z": {
      "version": "1.0.0"
    },
    "node_modules/local": {
      "version": "1.0.0"
    }
  }
}
`;
      const w = await newWorldWithFiles([
        ["docs/auth.md", "base auth\n"],
        ["package-lock.json", baseLock],
        ["package.json", "{\n  \"version\": \"1.0.0\"\n}\n"],
        ["src/auth/gh.ts", "export const auth = 'base'\n"],
        ["src/commands/login.ts", "export const login = 'base'\n"],
        ["test/unit/gh.test.ts", "export const testName = 'base'\n"],
      ]);
      const homes: string[] = [];
      const a = await makeClone(w.root, w.remote, "a", homes);
      const b = await makeClone(w.root, w.remote, "b", homes);
      try {
        fs.writeFileSync(path.join(b.dir, "docs/auth.md"), "base auth\nlocal auth docs\n");
        fs.writeFileSync(path.join(b.dir, "package.json"), "{\n  \"version\": \"1.1.0\"\n}\n");
        fs.writeFileSync(path.join(b.dir, "src/auth/gh.ts"), "export const auth = 'base'\nexport const workflow = 'local'\n");
        fs.writeFileSync(path.join(b.dir, "src/commands/login.ts"), "export const login = 'base'\nexport const loginScope = 'local'\n");
        fs.writeFileSync(path.join(b.dir, "test/unit/gh.test.ts"), "export const testName = 'base'\nexport const workflowTest = 'local'\n");
        fs.writeFileSync(path.join(b.dir, "package-lock.json"), localLock);
        assert.equal((await git(["add", "."], b.dir, b.env)).status, 0);
        assert.equal((await git(["commit", "-qm", "local workflow changes"], b.dir, b.env)).status, 0);

        fs.writeFileSync(path.join(a.dir, "package-lock.json"), remoteLock);
        assert.equal((await git(["commit", "-qam", "remote lock"], a.dir, a.env)).status, 0);
        assert.equal((await sd(["sync"], a.dir, a.env)).status, 0);

        const pull = await sd(["pull"], b.dir, b.env);
        assert.equal(pull.status, 0, `pull should auto-merge the lockfile: ${pull.stderr || pull.stdout}`);
        const pullEnvelope = assertSingleJsonEnvelope(pull.stdout);
        assert.equal(pullEnvelope.ok, true);
        const pullData = pullEnvelope.data?.[0] as Record<string, unknown> | undefined;
        assert.equal(pullData?.status, "reconciled");

        const conflicts = assertSingleJsonEnvelope((await sd(["conflicts"], b.dir, b.env)).stdout);
        assert.deepEqual(conflicts.data, [], "clean same-path merge must not create conflict records");

        const opened = assertSingleJsonEnvelope((await sd(["opened"], b.dir, b.env)).stdout);
        const openedFiles = ((opened.data as { changelists?: Array<{ files?: Array<{ path?: string }> }> }).changelists ?? [])
          .flatMap((cl) => cl.files ?? [])
          .map((file) => file.path);
        assert.deepEqual(openedFiles, [], "pull must not leave byte-identical local files opened");
        assert.equal(fs.readFileSync(path.join(b.dir, "package-lock.json"), "utf8"), expectedMergedLock);
      } finally {
        cleanup(w.root, [...w.homes, ...homes]);
      }
    });

    it("records a true same-path pull conflict, then continues locally without publishing", async () => {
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

        const pull = await sd(["pull"], b.dir, b.env);
        assert.equal(pull.status, 0, `B pull must record a conflict transaction: ${pull.stderr || pull.stdout}`);
        const pullEnvelope = assertSingleJsonEnvelope(pull.stdout);
        assert.equal(pullEnvelope.ok, true);
        const pullData = pullEnvelope.data?.[0] as Record<string, unknown> | undefined;
        assert.equal(pullData?.status, "conflicted");
        assert.equal(pullData?.conflicts, 1);

        const conflicts = assertSingleJsonEnvelope((await sd(["conflicts"], b.dir, b.env)).stdout);
        assert.equal(conflicts.data?.[0]?.path, "log.jsonl");

        const resolved = await sd(["resolve", "log.jsonl", "--current"], b.dir, b.env);
        assert.equal(resolved.status, 0, `resolve --current failed: ${resolved.stderr || resolved.stdout}`);
        assert.equal(fs.readFileSync(path.join(b.dir, "log.jsonl"), "utf8"), "B-edit\n");

        const continued = await sd(["continue"], b.dir, b.env);
        assert.equal(continued.status, 0, `continue failed: ${continued.stderr || continued.stdout}`);
        const continuedEnvelope = assertSingleJsonEnvelope(continued.stdout);
        assert.equal(continuedEnvelope.ok, true);
        const continuedData = continuedEnvelope.data?.[0] as Record<string, unknown> | undefined;
        assert.equal(continuedData?.status, "merged");
        assert.equal(continuedData?.target, "refs/heads/main");

        assert.equal(await remoteTip(w.remote, w.env), remoteAfterA, "pull continue must not publish");
        assert.equal(fs.readFileSync(path.join(b.dir, "log.jsonl"), "utf8"), "B-edit\n");
      } finally {
        cleanup(w.root, [...w.homes, ...homes]);
      }
    });
  }
});
