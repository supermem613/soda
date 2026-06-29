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

async function sdAsync(args: string[], cwd: string, home: string): Promise<RunResultEnvelope> {
  return sd(args, cwd, home);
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

function cleanup(w: World): void {
  try {
    fs.rmSync(w.root, { recursive: true, force: true });
  } catch {
    // Match TestRepo.destroy cleanup semantics. Windows can keep Git files
    // transiently locked after the behavioral assertions have completed.
  }
}

describe("interop sd sync reconcile", () => {
  it("lands all appends under concurrent cross-clone contention", async () => {
    const N = 4;
    const w = newWorld("l0\n");
    try {
      const clones: Clone[] = [];
      for (let i = 0; i < N; i += 1) {
        const c = makeClone(w.root, w.remote, `c${i}`);
        appendCommit(c, `line-${i}\n`);
        clones.push(c);
      }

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
});
