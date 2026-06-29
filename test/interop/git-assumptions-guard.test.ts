import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { spawnSync } from "node:child_process";

import { ensureSdExcluded } from "../../src/workspace/paths.js";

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

interface World {
  root: string;
  remote: string;
}

interface Clone {
  dir: string;
  home: string;
}

function newWorld(baseContent: string): World {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-git-guard-")));
  const remote = path.join(root, "remote.git");
  assert.equal(git(["init", "--bare", "-b", "main", remote], root).status, 0);

  const seed = makeClone(root, remote, "seed");
  fs.writeFileSync(path.join(seed.dir, "log.jsonl"), baseContent);
  assert.equal(git(["add", "log.jsonl"], seed.dir, seed.home).status, 0);
  assert.equal(git(["commit", "-qm", "base"], seed.dir, seed.home).status, 0);
  assert.equal(git(["push", "-q", "origin", "main"], seed.dir, seed.home).status, 0);
  return { root, remote };
}

function makeClone(root: string, remote: string, name: string): Clone {
  const home = fs.mkdtempSync(path.join(root, `home-${name}-`));
  const dir = path.join(root, `clone-${name}`);
  assert.equal(git(["clone", "-q", remote, dir], root, home).status, 0);
  assert.equal(git(["config", "user.email", `${name}@t`], dir, home).status, 0);
  assert.equal(git(["config", "user.name", name], dir, home).status, 0);
  return { dir, home };
}

function appendCommit(c: Clone, line: string): void {
  fs.appendFileSync(path.join(c.dir, "log.jsonl"), line);
  assert.equal(git(["add", "log.jsonl"], c.dir, c.home).status, 0);
  const r = git(["commit", "-qm", `append ${line.trim()}`], c.dir, c.home);
  assert.equal(r.status, 0, `commit failed: ${r.stderr}`);
}

function remoteLog(remote: string): string {
  return git(["--git-dir", remote, "show", "main:log.jsonl"], remote).stdout;
}

function cleanup(world: World): void {
  fs.rmSync(world.root, { recursive: true, force: true });
}

describe("interop git assumptions guard", () => {
  it("ensureSdExcluded keeps .sd out of real git status", () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-git-guard-"));
    try {
      assert.equal(git(["init", "-q", "-b", "main"], root).status, 0);
      fs.mkdirSync(path.join(root, ".sd"), { recursive: true });
      fs.writeFileSync(path.join(root, ".sd", "marker"), "x", "utf8");
      ensureSdExcluded(root);

      const status = git(["status", "--porcelain", "--", ".sd"], root);
      assert.equal(status.status, 0, status.stderr);
      assert.equal(status.stdout, "");
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("raw git push rejects a divergent append", () => {
    const world = newWorld("l0\n");
    try {
      const a = makeClone(world.root, world.remote, "a");
      const b = makeClone(world.root, world.remote, "b");

      appendCommit(a, "lA\n");
      assert.equal(git(["push", "-q", "origin", "main"], a.dir, a.home).status, 0);

      appendCommit(b, "lB\n");
      const push = git(["push", "origin", "main"], b.dir, b.home);
      assert.notEqual(push.status, 0, "naive divergent push should be rejected");
      assert.match(push.stderr + push.stdout, /rejected|non-fast-forward|fetch first/i);

      assert.equal(remoteLog(world.remote), "l0\nlA\n");
    } finally {
      cleanup(world);
    }
  });
});
