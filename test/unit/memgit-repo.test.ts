import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { MemGitRepo } from "../../src/platform/memgit/repo.js";

function env(dir: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    GIT_CONFIG_GLOBAL: path.join(dir, "noglobal"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
  };
}

function mkRepo(): string {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "memgit-repo-")));
  assert.equal(spawnSync("git", ["init", "-q", dir], { env: env(dir) }).status, 0);
  return dir;
}

function git(dir: string, args: string[], input?: Buffer, extraEnv?: NodeJS.ProcessEnv): string {
  const r = spawnSync("git", args, { cwd: dir, env: { ...env(dir), ...extraEnv }, input });
  assert.equal(r.status, 0, `git ${args.join(" ")}: ${r.stderr?.toString()}`);
  return (r.stdout ?? Buffer.alloc(0)).toString("utf8").trim();
}

/** Real git's write-tree for a set of flat entries, via an isolated index. */
function gitWriteTree(dir: string, entries: Array<{ mode: string; oid: string; path: string }>): string {
  const idx = path.join(dir, `idx-${Math.random().toString(36).slice(2)}`);
  const e = { GIT_INDEX_FILE: idx };
  for (const { mode, oid, path: p } of entries) {
    git(dir, ["update-index", "--add", "--cacheinfo", `${mode},${oid},${p}`], undefined, e);
  }
  return git(dir, ["write-tree"], undefined, e);
}

describe("MemGitRepo tree round-trips with real git", () => {
  it("writeTree of nested paths matches git write-tree", () => {
    const dir = mkRepo();
    try {
      const blob = (s: string): string => git(dir, ["hash-object", "-w", "--stdin"], Buffer.from(s));
      const entries = [
        { mode: "100644", oid: blob("a\n"), path: "a.txt" },
        { mode: "100644", oid: blob("b\n"), path: "dir/b.txt" },
        { mode: "100755", oid: blob("#!/bin/sh\n"), path: "dir/run.sh" },
        { mode: "100644", oid: blob("c\n"), path: "dir/sub/c.txt" },
        { mode: "100644", oid: blob("z\n"), path: "z.txt" },
      ];
      const real = gitWriteTree(dir, entries);

      const repo = new MemGitRepo();
      for (const e of entries) {
        repo.updateIndexAdd(e.path, e.mode, e.oid);
      }
      assert.equal(repo.writeTree(), real, "tree oid mismatch");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("readTree then writeTree reproduces the same tree oid and entries", () => {
    const dir = mkRepo();
    try {
      const blob = (s: string): string => git(dir, ["hash-object", "-w", "--stdin"], Buffer.from(s));
      const entries = [
        { mode: "100644", oid: blob("a\n"), path: "a.txt" },
        { mode: "100644", oid: blob("c\n"), path: "dir/sub/c.txt" },
      ];
      // Materialize the tree objects in the MemGitRepo by writing it first.
      const repo = new MemGitRepo();
      for (const e of entries) {
        repo.updateIndexAdd(e.path, e.mode, e.oid);
      }
      const treeOid = repo.writeTree();

      // Now wipe the index and rebuild it from the tree.
      repo.clearIndex();
      repo.readTree(treeOid);
      const got = repo.indexEntries();
      assert.deepEqual(
        got.map((e) => `${e.mode} ${e.oid} ${e.path}`).sort(),
        entries.map((e) => `${e.mode} ${e.oid} ${e.path}`).sort(),
      );
      assert.equal(repo.writeTree(), treeOid, "round-trip tree oid mismatch");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("removing an index entry yields git's tree without that path", () => {
    const dir = mkRepo();
    try {
      const blob = (s: string): string => git(dir, ["hash-object", "-w", "--stdin"], Buffer.from(s));
      const a = { mode: "100644", oid: blob("a\n"), path: "a.txt" };
      const b = { mode: "100644", oid: blob("b\n"), path: "dir/b.txt" };
      const real = gitWriteTree(dir, [a]); // only a.txt

      const repo = new MemGitRepo();
      repo.updateIndexAdd(a.path, a.mode, a.oid);
      repo.updateIndexAdd(b.path, b.mode, b.oid);
      repo.updateIndexRemove(b.path);
      assert.equal(repo.writeTree(), real);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("HEAD symref resolution follows refs", () => {
    const repo = new MemGitRepo();
    assert.equal(repo.resolveHead(), null, "unborn HEAD resolves to null");
    repo.setRef("refs/heads/main", "a".repeat(40));
    assert.equal(repo.resolveHead(), "a".repeat(40));
    repo.setHead("b".repeat(40));
    assert.equal(repo.resolveHead(), "b".repeat(40), "detached HEAD resolves to its oid");
  });
});
