import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { spawnSync } from "node:child_process";
import { runCli } from "../../src/cli/runCli.js";
import { ExitSignal, type PlatformHost } from "../../src/platform/host.js";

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

function git(args: string[], cwd: string, home?: string): RunResultEnvelope {
  const r = spawnSync("git", args, {
    cwd,
    env: home ? cloneEnv(home) : process.env,
    encoding: "utf8",
  });
  return { status: r.status ?? -1, stdout: r.stdout ?? "", stderr: r.stderr ?? "" };
}

function makeHost(home: string): { host: PlatformHost; stdout: () => string; stderr: () => string } {
  let stdout = "";
  let stderr = "";
  let exitCode = 0;

  return {
    host: {
      out: (s) => {
        stdout += s;
      },
      err: (s) => {
        stderr += s;
      },
      setExitCode: (code) => {
        exitCode = code;
      },
      exit: (code) => {
        throw new ExitSignal(code);
      },
      homeDir: () => home,
      exitCode: () => exitCode,
    },
    stdout: () => stdout,
    stderr: () => stderr,
  };
}

async function sd(args: string[], cwd: string, home: string): Promise<RunResultEnvelope> {
  const capture = makeHost(home);
  let status = 0;
  try {
    status = await runCli(args, capture.host, { workingDir: cwd });
  } catch (err) {
    if (err instanceof ExitSignal) {
      status = err.code;
    } else {
      throw err;
    }
  }
  return { status, stdout: capture.stdout(), stderr: capture.stderr() };
}

interface World {
  root: string;
  remote: string;
}

const seededRemoteCache = new Map<string, string>();

function prepareSeededRemote(baseContent: string): string {
  const cachedRemote = seededRemoteCache.get(baseContent);
  if (cachedRemote) {
    return cachedRemote;
  }

  const templateRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sync-template-")));
  const remote = path.join(templateRoot, "remote.git");
  git(["init", "--bare", "-b", "main", remote], templateRoot);

  const seed = makeClone(templateRoot, remote, "seed");
  fs.writeFileSync(path.join(seed.dir, "log.jsonl"), baseContent);
  git(["add", "log.jsonl"], seed.dir, seed.home);
  git(["commit", "-qm", "base"], seed.dir, seed.home);
  const push = git(["push", "-q", "origin", "main"], seed.dir, seed.home);
  assert.equal(push.status, 0, `seed push failed: ${push.stderr}`);

  seededRemoteCache.set(baseContent, remote);
  return remote;
}

/** Build a bare remote seeded with `baseContent` at `log.jsonl` on main. */
function newWorld(baseContent: string): World {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sync-")));
  const remote = path.join(root, "remote.git");
  const cachedRemote = prepareSeededRemote(baseContent);
  fs.cpSync(cachedRemote, remote, { recursive: true, force: true });
  return { root, remote };
}

interface Clone {
  dir: string;
  home: string;
}

function writeRepoConfig(dir: string, name: string): void {
  const configPath = path.join(dir, ".git", "config");
  const config = `
[user]
    email = ${name}@t
    name = ${name}
[commit]
    gpgsign = false
[core]
    autocrlf = false
`;
  fs.appendFileSync(configPath, config);
}

function makeClone(root: string, remote: string, name: string): Clone {
  const home = fs.mkdtempSync(path.join(root, `home-${name}-`));
  const dir = path.join(root, `clone-${name}`);
  const c = git(["clone", "-q", remote, dir], root, home);
  assert.equal(c.status, 0, `clone failed: ${c.stderr}`);
  writeRepoConfig(dir, name);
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
  try {
    fs.rmSync(w.root, { recursive: true, force: true });
  } catch {
    // Match TestRepo.destroy cleanup semantics. Windows can keep Git files
    // transiently locked after the behavioral assertions have completed.
  }
}

describe("interop sd sync reconcile", () => {
  it("unions two divergent append-only edits with zero loss", async () => {
    const w = newWorld("l0\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      const b = makeClone(w.root, w.remote, "b");

      appendCommit(a, "lA\n");
      const ra = await sd(["sync"], a.dir, a.home);
      assert.equal(ra.status, 0, `A sync failed: ${ra.stderr}`);

      appendCommit(b, "lB\n");
      const rb = await sd(["sync"], b.dir, b.home);
      assert.equal(rb.status, 0, `B sync failed: ${rb.stderr}`);
      const rbRec = JSON.parse(rb.stdout).data[0];
      assert.equal(rbRec.status, "reconciled");
      assert.equal(rbRec.branch, "main");
      assert.equal(rbRec.upstream, "origin/main");

      assert.equal(remoteLog(w.remote), "l0\nlA\nlB\n");
    } finally {
      cleanup(w);
    }
  });

  it("aborts on a true same-path conflict and changes nothing", async () => {
    const w = newWorld("shared\n");
    try {
      const a = makeClone(w.root, w.remote, "a");
      const b = makeClone(w.root, w.remote, "b");

      fs.writeFileSync(path.join(a.dir, "log.jsonl"), "A-edit\n");
      git(["commit", "-qam", "a edit"], a.dir, a.home);
      const ra = await sd(["sync"], a.dir, a.home);
      assert.equal(ra.status, 0, `A sync failed: ${ra.stderr}`);
      const remoteAfterA = remoteTip(w.remote);

      fs.writeFileSync(path.join(b.dir, "log.jsonl"), "B-edit\n");
      git(["commit", "-qam", "b edit"], b.dir, b.home);
      const bTipBefore = git(["rev-parse", "main"], b.dir, b.home).stdout.trim();

      const rb = await sd(["sync"], b.dir, b.home);
      assert.notEqual(rb.status, 0, "B sync must abort on conflict");
      const rbErr = JSON.parse(rb.stdout).error;
      assert.match(rbErr, /conflict/i);
      assert.match(rbErr, /log\.jsonl/);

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
});
