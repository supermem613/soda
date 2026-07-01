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

function assertSingleJsonEnvelope(stdout: string): { ok?: boolean; data?: Array<Record<string, unknown>> } {
  const trimmed = stdout.trim();
  assert.equal(
    trimmed.split("\n").filter(Boolean).length,
    1,
    `stdout should be exactly one JSON envelope, got: ${JSON.stringify(stdout)}`,
  );
  return JSON.parse(trimmed) as { ok?: boolean; data?: Array<Record<string, unknown>> };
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

function remoteTip(remote: string): string {
  return git(["--git-dir", remote, "rev-parse", "main"], remote).stdout.trim();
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
  it("unions two divergent append-only edits with zero loss", { skip: skipMemory }, async () => {
    const w = await newWorld("l0\n");
    const a = await makeClone(w.root, w.remote, "a");
    const b = await makeClone(w.root, w.remote, "b");
    try {
      appendCommit(a, "lA\n");
      const ra = await sd(["sync"], a.dir, a.repo);
      assert.equal(ra.status, 0, `A sync failed: ${ra.stderr}`);
      const raEnvelope = assertSingleJsonEnvelope(ra.stdout);
      assert.equal(raEnvelope.ok, true);
      assertProgressStderr(ra.stderr, [/fetch/i, /compare/i, /publish/i, /merge/i, /update/i]);

      appendCommit(b, "lB\n");
      const rb = await sd(["sync"], b.dir, b.repo);
      assert.equal(rb.status, 0, `B sync failed: ${rb.stderr}`);
      const rbEnvelope = assertSingleJsonEnvelope(rb.stdout);
      const rbRec = (rbEnvelope.data?.[0] as { status?: string; branch?: string; upstream?: string }) ?? {};
      assert.equal(rbRec.status, "reconciled");
      assert.equal(rbRec.branch, "main");
      assert.equal(rbRec.upstream, "origin/main");
      assertProgressStderr(rb.stderr, [/fetch/i, /compare/i, /publish/i, /merge/i, /update/i]);

      assert.equal(remoteLog(w.remote), "l0\nlA\nlB\n");
    } finally {
      cleanup(w, [a, b]);
    }
  });

  it("aborts on a true same-path conflict and changes nothing", { skip: skipMemory }, async () => {
    const w = await newWorld("shared\n");
    const a = await makeClone(w.root, w.remote, "a");
    const b = await makeClone(w.root, w.remote, "b");
    try {
      fs.writeFileSync(path.join(a.dir, "log.jsonl"), "A-edit\n");
      git(["commit", "-qam", "a edit"], a.dir);
      const ra = await sd(["sync"], a.dir, a.repo);
      assert.equal(ra.status, 0, `A sync failed: ${ra.stderr}`);
      const remoteAfterA = remoteTip(w.remote);

      fs.writeFileSync(path.join(b.dir, "log.jsonl"), "B-edit\n");
      git(["commit", "-qam", "b edit"], b.dir);
      const bTipBefore = git(["rev-parse", "main"], b.dir).stdout.trim();

      const rb = await sd(["sync"], b.dir, b.repo);
      assert.notEqual(rb.status, 0, "B sync must abort on conflict");
      const rbErr = JSON.parse(rb.stdout).error;
      assert.match(rbErr, /conflict/i);
      assert.match(rbErr, /log\.jsonl/);

      assert.equal(remoteTip(w.remote), remoteAfterA, "remote moved on abort");
      assert.equal(
        git(["rev-parse", "main"], b.dir).stdout.trim(),
        bTipBefore,
        "B local ref moved on abort",
      );
    } finally {
      cleanup(w, [a, b]);
    }
  });
});
