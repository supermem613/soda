import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { MemGitBackend } from "../../src/platform/memgit/backend.js";

function gitEnv(dir: string, extra?: NodeJS.ProcessEnv): NodeJS.ProcessEnv {
  return {
    ...process.env,
    GIT_CONFIG_GLOBAL: path.join(dir, "noglobal"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
    ...extra,
  };
}

function realGit(dir: string, args: string[], input?: Buffer, extra?: NodeJS.ProcessEnv): { status: number; stdout: string } {
  const r = spawnSync("git", args, { cwd: dir, env: gitEnv(dir, extra), input });
  return { status: r.status ?? -1, stdout: (r.stdout ?? Buffer.alloc(0)).toString("utf8") };
}

function mkRepo(): string {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "backend-")));
  assert.equal(spawnSync("git", ["init", "-q", "-b", "main", dir], { env: gitEnv(dir) }).status, 0);
  return dir;
}

describe("MemGitBackend matches real git for the plumbing subset", () => {
  it("hash-object (-w and no-write) matches git", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      for (const content of [Buffer.from("hello\n"), Buffer.from([0, 1, 2, 255])]) {
        const real = realGit(dir, ["hash-object", "--stdin"], content).stdout.trim();
        const mine = be.run(["hash-object", "-w", "--stdin"], { cwd: dir, stdin: content }).stdout.toString().trim();
        assert.equal(mine, real);
        const noWrite = be.run(["hash-object", "--stdin"], { cwd: dir, stdin: content }).stdout.toString().trim();
        assert.equal(noWrite, real);
      }
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("scratch-index write-tree matches git's write-tree", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      const idx = path.join(dir, "scratch-idx");
      const env = { GIT_INDEX_FILE: idx };
      const blob = (s: string): string =>
        be.run(["hash-object", "-w", "--stdin"], { cwd: dir, stdin: Buffer.from(s) }).stdout.toString().trim();
      const realBlob = (s: string): string => realGit(dir, ["hash-object", "-w", "--stdin"], Buffer.from(s)).stdout.trim();

      const entries: Array<[string, string, string]> = [
        ["100644", "a.txt", "a\n"],
        ["100644", "dir/b.txt", "b\n"],
        ["100755", "dir/run.sh", "#!/bin/sh\n"],
      ];
      // real git via its own scratch index
      const realIdx = path.join(dir, "real-idx");
      for (const [mode, p, content] of entries) {
        const oid = realBlob(content);
        realGit(dir, ["update-index", "--add", "--cacheinfo", `${mode},${oid},${p}`], undefined, { GIT_INDEX_FILE: realIdx });
      }
      const realTree = realGit(dir, ["write-tree"], undefined, { GIT_INDEX_FILE: realIdx }).stdout.trim();
      // backend
      for (const [mode, p, content] of entries) {
        const oid = blob(content);
        be.run(["update-index", "--add", "--cacheinfo", `${mode},${oid},${p}`], { cwd: dir, env });
      }
      const mineTree = be.run(["write-tree"], { cwd: dir, env }).stdout.toString().trim();
      assert.equal(mineTree, realTree);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("commit-tree + update-ref + rev-parse/cat-file/rev-list round-trip internally", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      const blob = be.run(["hash-object", "-w", "--stdin"], { cwd: dir, stdin: Buffer.from("x\n") }).stdout.toString().trim();
      const idx = path.join(dir, "i");
      const env = { GIT_INDEX_FILE: idx };
      be.run(["update-index", "--add", "--cacheinfo", `100644,${blob},f.txt`], { cwd: dir, env });
      const tree = be.run(["write-tree"], { cwd: dir, env }).stdout.toString().trim();

      const c1 = be.run(["commit-tree", tree, "-m", "first"], { cwd: dir }).stdout.toString().trim();
      be.run(["update-ref", "--no-deref", "HEAD", c1], { cwd: dir });
      assert.equal(be.run(["rev-parse", "HEAD"], { cwd: dir }).stdout.toString().trim(), c1);
      assert.equal(be.run(["cat-file", "-t", c1], { cwd: dir }).stdout.toString().trim(), "commit");

      const c2 = be.run(["commit-tree", tree, "-p", c1, "-m", "second"], { cwd: dir }).stdout.toString().trim();
      be.run(["update-ref", "--no-deref", "HEAD", c2], { cwd: dir });
      assert.equal(be.run(["rev-list", c2, "--count"], { cwd: dir }).stdout.toString().trim(), "2");
      assert.equal(be.run(["rev-list", `${c1}..${c2}`, "--count"], { cwd: dir }).stdout.toString().trim(), "1");
      assert.equal(be.run(["merge-base", "--is-ancestor", c1, c2], { cwd: dir }).status, 0);
      assert.equal(be.run(["merge-base", "--is-ancestor", c2, c1], { cwd: dir }).status, 1);

      // <ref>:<path> blob lookup + batch-check
      assert.equal(be.run(["rev-parse", `${c1}^{commit}`], { cwd: dir }).stdout.toString().trim(), c1);
      const bc = be.run(["cat-file", "--batch-check"], { cwd: dir, stdin: Buffer.from(`HEAD:f.txt\nHEAD:missing\n`) }).stdout.toString();
      assert.match(bc, new RegExp(`^${blob} blob 2`));
      assert.match(bc, /HEAD:missing missing/);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("ls-tree -r matches git (with and without --name-only)", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      const blob = (s: string): string =>
        be.run(["hash-object", "-w", "--stdin"], { cwd: dir, stdin: Buffer.from(s) }).stdout.toString().trim();
      const idx = path.join(dir, "i");
      const env = { GIT_INDEX_FILE: idx };
      be.run(["update-index", "--add", "--cacheinfo", `100644,${blob("a\n")},a.txt`], { cwd: dir, env });
      be.run(["update-index", "--add", "--cacheinfo", `100644,${blob("c\n")},dir/c.txt`], { cwd: dir, env });
      const tree = be.run(["write-tree"], { cwd: dir, env }).stdout.toString().trim();
      const c = be.run(["commit-tree", tree, "-m", "c"], { cwd: dir }).stdout.toString().trim();
      be.run(["update-ref", "--no-deref", "HEAD", c], { cwd: dir });

      const full = be.run(["ls-tree", "-r", "HEAD"], { cwd: dir }).stdout.toString();
      assert.match(full, /100644 blob [0-9a-f]{40}\ta\.txt\n/);
      assert.match(full, /100644 blob [0-9a-f]{40}\tdir\/c\.txt\n/);
      const names = be.run(["ls-tree", "-r", "--name-only", "HEAD"], { cwd: dir }).stdout.toString();
      assert.equal(names, "a.txt\ndir/c.txt\n");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("hard-fails out-of-subset verbs with a real-required hint", () => {
    const be = new MemGitBackend();
    for (const verb of ["rebase", "fetch", "push", "worktree", "reset", "checkout", "status"]) {
      const r = be.run([verb], { cwd: "/x" });
      assert.notEqual(r.status, 0, `${verb} should fail`);
      assert.match(r.stderr, /real-required/);
    }
  });

  it("delegates merge-file to real git for byte-identical conflict markers", () => {
    const dir = mkRepo();
    try {
      const be = new MemGitBackend();
      const ours = path.join(dir, "ours");
      const base = path.join(dir, "base");
      const theirs = path.join(dir, "theirs");
      fs.writeFileSync(base, "L1\nL2\nL3\n");
      fs.writeFileSync(ours, "L1\nOURS\nL3\n");
      fs.writeFileSync(theirs, "L1\nTHEIRS\nL3\n");
      const r = be.run(["merge-file", "-p", ours, base, theirs], { cwd: dir });
      assert.notEqual(r.status, 0, "conflicting merge returns nonzero");
      const out = r.stdout.toString("utf8");
      assert.match(out, /<<<<<<< /);
      assert.match(out, /=======/);
      assert.match(out, />>>>>>> /);
      assert.match(out, /OURS/);
      assert.match(out, /THEIRS/);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("config read reports not-set (status 1) so context build treats origin as absent", () => {
    const be = new MemGitBackend();
    const r = be.run(["config", "--get", "remote.origin.url"], { cwd: "/x" });
    assert.equal(r.status, 1);
    assert.equal(r.stdout.length, 0);
  });
});
