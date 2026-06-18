import { describe, it, before } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { spawnSync, spawn } from "node:child_process";

/**
 * Integration coverage for `sd resolve`, the divergence reconciler.
 *
 * Each clone runs the built sd binary against a shared bare remote with its
 * OWN isolated HOME so ~/.sd sidecar state and the per-repo lock do not
 * coordinate across clones. The only cross-clone coordinator is the remote
 * ref fast-forward compare-and-swap, which is exactly the mechanism under
 * test. These tests prove:
 *   1. Two divergent append-only edits union with zero loss.
 *   2. A true same-path conflict aborts and changes nothing.
 *   3. N concurrent appenders all land under real contention (the friction
 *      removal that motivates the command).
 *   4. The raw git mechanism rejects a divergent append, the red baseline.
 */

const DIST_CLI = path.resolve(process.cwd(), "dist", "cli.js");

// These tests assert resolve's human-facing text contract (stdout narration and
// stderr conflict messages). Output format is orthogonal to the divergence
// behavior under test, so pin the text bypass the same way the e2e harness does.
// JSON default is proven separately in default-format.test.ts.
const FORMAT_FLAGS = new Set(["--text", "--json", "-Mj", "-ztag", "-G"]);

function withTextBypass(args: string[]): string[] {
  if (args.length === 0 || args.some((a) => FORMAT_FLAGS.has(a))) {
    return args;
  }
  return [...args, "--text"];
}

interface RunResult {
  status: number;
  stdout: string;
  stderr: string;
}

function cloneEnv(home: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    HOME: home,
    USERPROFILE: home,
    LOCALAPPDATA: path.join(home, "AppData", "Local"),
    GIT_CONFIG_GLOBAL: path.join(home, ".gitconfig-empty"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
  };
}

function git(args: string[], cwd: string, home?: string): RunResult {
  const r = spawnSync("git", args, {
    cwd,
    env: home ? cloneEnv(home) : process.env,
    encoding: "utf8",
  });
  return { status: r.status ?? -1, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
}

function sd(args: string[], cwd: string, home: string): RunResult {
  const r = spawnSync("node", [DIST_CLI, ...withTextBypass(args)], { cwd, env: cloneEnv(home), encoding: "utf8" });
  return { status: r.status ?? -1, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
}

function sdAsync(args: string[], cwd: string, home: string): Promise<RunResult> {
  return new Promise((resolve) => {
    const child = spawn("node", [DIST_CLI, ...withTextBypass(args)], { cwd, env: cloneEnv(home) });
    let stdout = "";
    let stderr = "";
    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");
    child.stdout.on("data", (d: string) => (stdout += d));
    child.stderr.on("data", (d: string) => (stderr += d));
    child.on("close", (code) => resolve({ status: code ?? -1, stdout, stderr }));
  });
}

interface World {
  root: string;
  remote: string;
}

/** Build a bare remote seeded with `baseContent` at `log.jsonl` on main. */
function newWorld(baseContent: string): World {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-resolve-")));
  const remote = path.join(root, "remote.git");
  git(["init", "--bare", "-b", "main", remote], root);

  const seed = makeClone(root, remote, "seed");
  fs.writeFileSync(path.join(seed.dir, "log.jsonl"), baseContent);
  git(["add", "log.jsonl"], seed.dir, seed.home);
  git(["commit", "-qm", "base"], seed.dir, seed.home);
  const push = git(["push", "-q", "origin", "main"], seed.dir, seed.home);
  assert.equal(push.status, 0, `seed push failed: ${push.stderr}`);
  return { root, remote };
}

interface Clone {
  dir: string;
  home: string;
}

function makeClone(root: string, remote: string, name: string): Clone {
  const home = fs.mkdtempSync(path.join(root, `home-${name}-`));
  const dir = path.join(root, `clone-${name}`);
  const c = git(["clone", "-q", remote, dir], root, home);
  assert.equal(c.status, 0, `clone failed: ${c.stderr}`);
  git(["config", "user.email", `${name}@t`], dir, home);
  git(["config", "user.name", name], dir, home);
  return { dir, home };
}

/** Append a line to log.jsonl and commit it locally (no push). */
function appendCommit(c: Clone, line: string): void {
  fs.appendFileSync(path.join(c.dir, "log.jsonl"), line);
  git(["add", "log.jsonl"], c.dir, c.home);
  const r = git(["commit", "-qm", `append ${line.trim()}`], c.dir, c.home);
  assert.equal(r.status, 0, `commit failed: ${r.stderr}`);
}

/** Read log.jsonl directly from the bare remote's main tip. */
function remoteLog(remote: string): string {
  return git(["--git-dir", remote, "show", "main:log.jsonl"], remote).stdout;
}

function remoteTip(remote: string): string {
  return git(["--git-dir", remote, "rev-parse", "main"], remote).stdout.trim();
}

function cleanup(w: World): void {
  fs.rmSync(w.root, { recursive: true, force: true });
}

/**
 * Install a pre-receive hook on the bare remote that rejects every push with a
 * fixed message. This stands in for a protected branch, a policy gate, or any
 * server-side hook that declines a push permanently rather than under
 * contention.
 */
function installRejectHook(remote: string, message: string): void {
  const hookDir = path.join(remote, "hooks");
  fs.mkdirSync(hookDir, { recursive: true });
  const hook = path.join(hookDir, "pre-receive");
  fs.writeFileSync(hook, `#!/bin/sh\necho "${message}" 1>&2\nexit 1\n`);
  fs.chmodSync(hook, 0o755);
}

describe("integration sd resolve", () => {
  before(() => {
    if (!fs.existsSync(DIST_CLI)) {
      throw new Error(`Missing built CLI at ${DIST_CLI}. Run \`npm run build\` first.`);
    }
  });

  it("unions two divergent append-only edits with zero loss", () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      const b = makeClone(w.root, w.remote, "b");

      // A appends and publishes first; remote becomes l0,lA.
      appendCommit(a, "lA\n");
      const ra = sd(["resolve"], a.dir, a.home);
      assert.equal(ra.status, 0, `A resolve failed: ${ra.stderr}`);

      // B appended from the same base and is now divergent from the remote.
      appendCommit(b, "lB\n");
      const rb = sd(["resolve"], b.dir, b.home);
      assert.equal(rb.status, 0, `B resolve failed: ${rb.stderr}`);
      assert.match(rb.stdout, /Resolved main with origin\/main/);

      // Every line from both sides survives, in upstream-then-ours order.
      assert.equal(remoteLog(w.remote), "l0\nlA\nlB\n");
    } finally {
      cleanup(w);
    }
  });

  it("aborts on a true same-path conflict and changes nothing", () => {
    const w = newWorld("shared\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      const b = makeClone(w.root, w.remote, "b");

      // Both rewrite the same line differently. Not append-only -> conflict.
      fs.writeFileSync(path.join(a.dir, "log.jsonl"), "A-edit\n");
      git(["commit", "-qam", "a edit"], a.dir, a.home);
      const ra = sd(["resolve"], a.dir, a.home);
      assert.equal(ra.status, 0, `A resolve failed: ${ra.stderr}`);
      const remoteAfterA = remoteTip(w.remote);

      fs.writeFileSync(path.join(b.dir, "log.jsonl"), "B-edit\n");
      git(["commit", "-qam", "b edit"], b.dir, b.home);
      const bTipBefore = git(["rev-parse", "main"], b.dir, b.home).stdout.trim();

      const rb = sd(["resolve"], b.dir, b.home);
      assert.notEqual(rb.status, 0, "B resolve must abort on conflict");
      assert.match(rb.stderr, /conflict/i);
      assert.match(rb.stderr, /log\.jsonl/);

      // Abort changes nothing: remote tip and B's local tip are untouched.
      assert.equal(remoteTip(w.remote), remoteAfterA, "remote moved on abort");
      assert.equal(
        git(["rev-parse", "main"], b.dir, b.home).stdout.trim(),
        bTipBefore,
        "B local ref moved on abort",
      );
    } finally {
      cleanup(w);
    }
  });

  it("lands all appends under concurrent cross-clone contention", async () => {
    const N = 6;
    const w = newWorld("l0\n");
    try {
      const clones: Clone[] = [];
      for (let i = 0; i < N; i += 1) {
        const c = makeClone(w.root, w.remote, `c${i}`);
        appendCommit(c, `line-${i}\n`);
        clones.push(c);
      }

      // Race every appender's resolve at once. The remote ref CAS plus retry
      // is the only coordinator across these independent clones.
      const results = await Promise.all(clones.map((c) => sdAsync(["resolve"], c.dir, c.home)));
      results.forEach((r, i) => {
        assert.equal(r.status, 0, `clone ${i} resolve failed: ${r.stderr}`);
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
      cleanup(w);
    }
  });

  it("raw git push rejects a divergent append (red baseline)", () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      const b = makeClone(w.root, w.remote, "b");

      appendCommit(a, "lA\n");
      assert.equal(git(["push", "-q", "origin", "main"], a.dir, a.home).status, 0);

      // B diverged from the same base. A naive push with no reconcile is
      // rejected non-fast-forward, which is the friction sd resolve removes.
      appendCommit(b, "lB\n");
      const push = git(["push", "origin", "main"], b.dir, b.home);
      assert.notEqual(push.status, 0, "naive divergent push should be rejected");
      assert.match(push.stderr, /rejected|non-fast-forward|fetch first/i);

      // sd resolve then lands B's line on top with zero loss.
      const rb = sd(["resolve"], b.dir, b.home);
      assert.equal(rb.status, 0, `B resolve failed: ${rb.stderr}`);
      assert.equal(remoteLog(w.remote), "l0\nlA\nlB\n");
    } finally {
      cleanup(w);
    }
  });

  it("surfaces a permanent push reject loudly instead of exhausting retries", () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      // A is strictly ahead of an unchanged remote, so resolve takes the
      // already-ahead publish path and pushes. A pre-receive hook then rejects
      // that push permanently, the way a protected branch or policy gate would.
      appendCommit(a, "lA\n");
      installRejectHook(w.remote, "pre-receive hook declined: protected branch");

      const ra = sd(["resolve"], a.dir, a.home);

      assert.notEqual(ra.status, 0, "resolve must fail on a permanent push reject");
      // The real remote reason is surfaced, not swallowed by a retry loop.
      assert.match(ra.stderr, /pre-receive hook declined|protected branch/i);
      // It is reported as a rejected push, not as a misleading retry exhaustion.
      assert.match(ra.stderr, /rejected/i);
      assert.doesNotMatch(
        ra.stderr,
        /could not converge|exhausted/i,
        "a permanent reject must not be reported as retry exhaustion",
      );

      // The remote tip is unchanged: the hook rejected the only push attempt.
      assert.equal(remoteLog(w.remote), "l0\n");
    } finally {
      cleanup(w);
    }
  });
});
