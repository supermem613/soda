import { describe, it, before } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { spawnSync, spawn } from "node:child_process";

/**
 * Integration coverage for the divergence reconciler driven through `sd sync`
 * (the pull + publish super-set). `sd pull` shares the same engine without the
 * publish half.
 *
 * Each clone runs the built sd binary against a shared bare remote with its
 * OWN isolated HOME so ~/.sd workspace state and the per-repo lock do not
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

// soda is JSON-only: every sd command emits a JSON envelope on stdout, and
// SodaError failures are JSON on stdout too (not human text on stderr). These
// tests parse that JSON.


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
  const r = spawnSync("node", [DIST_CLI, ...args], { cwd, env: cloneEnv(home), encoding: "utf8" });
  return { status: r.status ?? -1, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
}

function sdAsync(args: string[], cwd: string, home: string): Promise<RunResult> {
  return new Promise((resolve) => {
    const child = spawn("node", [DIST_CLI, ...args], { cwd, env: cloneEnv(home) });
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
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sync-")));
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

/**
 * A fresh repo on an unborn `main` (no commits yet) whose origin points at the
 * shared remote. Used to prove preview mirrors the real "no commits" failure
 * rather than inventing a publish.
 */
function freshRepo(root: string, remote: string, name: string): Clone {
  const home = fs.mkdtempSync(path.join(root, `home-${name}-`));
  const dir = path.join(root, `fresh-${name}`);
  fs.mkdirSync(dir, { recursive: true });
  assert.equal(git(["init", "-q", "-b", "main", dir], root, home).status, 0);
  git(["remote", "add", "origin", remote], dir, home);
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

describe("integration sd sync reconcile", () => {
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
      const ra = sd(["sync"], a.dir, a.home);
      assert.equal(ra.status, 0, `A sync failed: ${ra.stderr}`);

      // B appended from the same base and is now divergent from the remote.
      appendCommit(b, "lB\n");
      const rb = sd(["sync"], b.dir, b.home);
      assert.equal(rb.status, 0, `B sync failed: ${rb.stderr}`);
      const rbRec = JSON.parse(rb.stdout).data[0];
      assert.equal(rbRec.status, "reconciled");
      assert.equal(rbRec.branch, "main");
      assert.equal(rbRec.upstream, "origin/main");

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
      const ra = sd(["sync"], a.dir, a.home);
      assert.equal(ra.status, 0, `A sync failed: ${ra.stderr}`);
      const remoteAfterA = remoteTip(w.remote);

      fs.writeFileSync(path.join(b.dir, "log.jsonl"), "B-edit\n");
      git(["commit", "-qam", "b edit"], b.dir, b.home);
      const bTipBefore = git(["rev-parse", "main"], b.dir, b.home).stdout.trim();

      const rb = sd(["sync"], b.dir, b.home);
      assert.notEqual(rb.status, 0, "B sync must abort on conflict");
      const rbErr = JSON.parse(rb.stdout).error;
      assert.match(rbErr, /conflict/i);
      assert.match(rbErr, /log\.jsonl/);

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

      // Race every appender's sync at once. The remote ref CAS plus retry
      // is the only coordinator across these independent clones.
      const results = await Promise.all(clones.map((c) => sdAsync(["sync"], c.dir, c.home)));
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
      // rejected non-fast-forward, which is the friction sd sync removes.
      appendCommit(b, "lB\n");
      const push = git(["push", "origin", "main"], b.dir, b.home);
      assert.notEqual(push.status, 0, "naive divergent push should be rejected");
      assert.match(push.stderr, /rejected|non-fast-forward|fetch first/i);

      // sd sync then lands B's line on top with zero loss.
      const rb = sd(["sync"], b.dir, b.home);
      assert.equal(rb.status, 0, `B sync failed: ${rb.stderr}`);
      assert.equal(remoteLog(w.remote), "l0\nlA\nlB\n");
    } finally {
      cleanup(w);
    }
  });

  it("surfaces a permanent push reject loudly instead of exhausting retries", () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      // A is strictly ahead of an unchanged remote, so sync takes the
      // already-ahead publish path and pushes. A pre-receive hook then rejects
      // that push permanently, the way a protected branch or policy gate would.
      appendCommit(a, "lA\n");
      installRejectHook(w.remote, "pre-receive hook declined: protected branch");

      const ra = sd(["sync"], a.dir, a.home);

      assert.notEqual(ra.status, 0, "sync must fail on a permanent push reject");
      // The real remote reason is surfaced, not swallowed by a retry loop.
      const raErr = JSON.parse(ra.stdout).error;
      assert.match(raErr, /pre-receive hook declined|protected branch/i);
      // It is reported as a rejected push, not as a misleading retry exhaustion.
      assert.match(raErr, /rejected/i);
      assert.doesNotMatch(
        raErr,
        /could not converge|exhausted/i,
        "a permanent reject must not be reported as retry exhaustion",
      );

      // The remote tip is unchanged: the hook rejected the only push attempt.
      assert.equal(remoteLog(w.remote), "l0\n");
    } finally {
      cleanup(w);
    }
  });

  it("sd pull on an ahead branch does not block on opened files", () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      // A is strictly ahead of an unchanged remote, so pull never moves the
      // working tree. An opened file must NOT block it: only the paths that
      // actually fast-forward the workspace are gated.
      appendCommit(a, "lA\n");
      // Make a real uncommitted change so log.jsonl is auto-discovered as
      // opened; soda has no mark-for-edit verb.
      fs.appendFileSync(path.join(a.dir, "log.jsonl"), "uncommitted\n");
      const open = sd(["opened"], a.dir, a.home);
      assert.equal(open.status, 0, `opened failed: ${open.stderr}`);
      const openFiles = JSON.parse(open.stdout).data.filter((d: { kind?: string }) => d.kind === "file");
      assert.ok(
        openFiles.some((f: { path?: string }) => /log\.jsonl/.test(f.path ?? "")),
        `log.jsonl should be opened: ${open.stdout}`,
      );

      const pull = sd(["pull"], a.dir, a.home);
      assert.equal(pull.status, 0, `pull must not block on opened files when ahead: ${pull.stderr}`);
      assert.match(JSON.parse(pull.stdout).data[0].status, /ahead/i);
      // pull never publishes, so the remote stays at the base.
      assert.equal(remoteLog(w.remote), "l0\n");
    } finally {
      cleanup(w);
    }
  });

  it("sd pull -n against an invalid remote surfaces the fetch error", () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      const out = sd(["pull", "-n", "-r", "definitelymissing"], a.dir, a.home);
      assert.notEqual(out.status, 0, "invalid-remote preview must error, not report up-to-date");
      assert.match(out.stderr + out.stdout, /fetch|remote|definitelymissing/i);
      assert.doesNotMatch(out.stdout, /up.to.date/i, "a failed fetch must not masquerade as up-to-date");
    } finally {
      cleanup(w);
    }
  });

  it("sd push -n against an invalid remote surfaces the fetch error", () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      const out = sd(["push", "-n", "-r", "definitelymissing"], a.dir, a.home);
      assert.notEqual(out.status, 0, "invalid-remote preview must error, not report would-publish");
      assert.match(out.stderr + out.stdout, /fetch|remote|definitelymissing/i);
      assert.doesNotMatch(out.stdout, /would publish/i, "a failed fetch must not masquerade as would-publish");
    } finally {
      cleanup(w);
    }
  });

  it("sd sync -n against a missing upstream branch reports a pending publish, not up-to-date", () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      // A new branch has no upstream on the remote: origin/feature does not
      // exist. Preview must not collapse a missing upstream into "up to date",
      // because the next sync would publish the branch.
      assert.equal(git(["checkout", "-q", "-b", "feature"], a.dir, a.home).status, 0);
      appendCommit(a, "lA\n");

      const preview = sd(["sync", "-n"], a.dir, a.home);
      assert.equal(preview.status, 0, `sync -n failed: ${preview.stderr}`);
      const previewRec = JSON.parse(preview.stdout).data[0];
      // A missing upstream is a pending publish: status "preview", every local
      // commit ahead, and not up-to-date.
      assert.equal(previewRec.status, "preview");
      assert.ok(previewRec.ahead >= 1, `expected ahead>=1, got ${JSON.stringify(previewRec)}`);
      assert.notEqual(previewRec.status, "up-to-date", "a missing upstream must not report up-to-date");
      // Preview changes nothing: the branch is still absent on the remote.
      assert.equal(
        git(["--git-dir", w.remote, "rev-parse", "--verify", "-q", "feature"], w.remote).status,
        1,
        "preview must not create the upstream branch",
      );

      // The real sync then publishes the branch the preview promised.
      const sync = sd(["sync"], a.dir, a.home);
      assert.equal(sync.status, 0, `sync failed: ${sync.stderr}`);
      assert.equal(
        git(["--git-dir", w.remote, "rev-parse", "--verify", "-q", "feature"], w.remote).status,
        0,
        "sync must publish the previously missing branch",
      );
    } finally {
      cleanup(w);
    }
  });

  it("preview on an unborn branch mirrors the real no-commits failure", () => {
    const w = newWorld("l0\n");
    try {
      // A fresh repo on an unborn main has nothing to reconcile or publish. The
      // real command errors; preview must error the same way, not invent a
      // 0-commit would-publish or a false up-to-date.
      const f = freshRepo(w.root, w.remote, "f");

      const real = sd(["pull"], f.dir, f.home);
      assert.notEqual(real.status, 0, "real pull on an unborn branch must error");
      assert.match(JSON.parse(real.stdout).error, /no commits/i);

      for (const verb of [["pull", "-n"], ["sync", "-n"]]) {
        const out = sd(verb, f.dir, f.home);
        assert.notEqual(out.status, 0, `${verb.join(" ")} on an unborn branch must error`);
        const err = JSON.parse(out.stdout);
        assert.match(err.error, /no commits/i);
        assert.equal(err.ok, false, "unborn preview is an error envelope, not a progress report");
      }
    } finally {
      cleanup(w);
    }
  });

  it("sd pull omits the pushed field in machine output; sd sync keeps it", () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      // A local commit on an unchanged remote: pull reports ahead without
      // pushing, sync publishes. The pushed field is meaningful only on the
      // publishing path, so pull must omit it and sync must keep it.
      appendCommit(a, "lA\n");

      const pull = JSON.parse(sd(["pull"], a.dir, a.home).stdout);
      assert.equal(pull.ok, true);
      assert.ok(!Object.prototype.hasOwnProperty.call(pull.data[0], "pushed"), "sd pull must omit pushed");

      const sync = JSON.parse(sd(["sync"], a.dir, a.home).stdout);
      assert.equal(sync.ok, true);
      assert.ok(Object.prototype.hasOwnProperty.call(sync.data[0], "pushed"), "sd sync must keep pushed");
      assert.equal(sync.data[0].pushed, true, "sync published the ahead commit");
    } finally {
      cleanup(w);
    }
  });
});
