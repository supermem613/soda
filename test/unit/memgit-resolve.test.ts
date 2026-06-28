import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { MemGitRepo } from "../../src/platform/memgit/repo.js";
import type { GitObjectType } from "../../src/platform/memgit/objects.js";

function gitEnv(dir: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    GIT_CONFIG_GLOBAL: path.join(dir, "noglobal"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
    GIT_AUTHOR_NAME: "T",
    GIT_AUTHOR_EMAIL: "t@t",
    GIT_COMMITTER_NAME: "T",
    GIT_COMMITTER_EMAIL: "t@t",
    GIT_AUTHOR_DATE: "1700000000 +0000",
    GIT_COMMITTER_DATE: "1700000000 +0000",
  };
}

function mkRepo(): string {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "memgit-resolve-")));
  assert.equal(spawnSync("git", ["init", "-q", "-b", "main", dir], { env: gitEnv(dir) }).status, 0);
  return dir;
}

function txt(dir: string, env: NodeJS.ProcessEnv, args: string[]): string {
  const r = spawnSync("git", args, { cwd: dir, env });
  assert.equal(r.status, 0, `git ${args.join(" ")}: ${r.stderr?.toString()}`);
  return (r.stdout ?? Buffer.alloc(0)).toString("utf8").trim();
}

/** Mirror every object in the real repo into the MemGitRepo, byte for byte. */
function mirrorAll(dir: string, env: NodeJS.ProcessEnv, repo: MemGitRepo): void {
  const list = txt(dir, env, ["rev-list", "--objects", "--all"]);
  for (const line of list.split("\n").filter(Boolean)) {
    const oid = line.split(" ")[0];
    const type = txt(dir, env, ["cat-file", "-t", oid]) as GitObjectType;
    const body = spawnSync("git", ["cat-file", type, oid], { cwd: dir, env }).stdout ?? Buffer.alloc(0);
    assert.equal(repo.writeObject(type, body), oid, `mirror oid mismatch for ${oid}`);
  }
}

describe("MemGitRepo rev-parse / blob lookup / ls-tree match real git", () => {
  it("resolves revs, blob paths, and recursive listings like git", () => {
    const dir = mkRepo();
    try {
      const env = gitEnv(dir);
      fs.writeFileSync(path.join(dir, "a.txt"), "a1\n");
      fs.mkdirSync(path.join(dir, "dir"));
      fs.writeFileSync(path.join(dir, "dir", "f.txt"), "f1\n");
      txt(dir, env, ["add", "-A"]);
      txt(dir, env, ["commit", "-qm", "c1"]);
      fs.writeFileSync(path.join(dir, "a.txt"), "a2\n");
      txt(dir, env, ["add", "-A"]);
      txt(dir, env, ["commit", "-qm", "c2"]);

      const head = txt(dir, env, ["rev-parse", "HEAD"]);
      const head1 = txt(dir, env, ["rev-parse", "HEAD~1"]);

      const repo = new MemGitRepo();
      mirrorAll(dir, env, repo);
      repo.setRef("refs/heads/main", head);
      repo.setHead("ref: refs/heads/main");

      assert.equal(repo.resolveRevToCommit("HEAD"), head);
      assert.equal(repo.resolveRevToCommit("main"), head);
      assert.equal(repo.resolveRevToCommit("HEAD~1"), head1);
      assert.equal(repo.resolveRevToCommit(`${head}^{commit}`), head);
      assert.equal(repo.resolveRevToCommit("HEAD~5"), null, "walking past root yields null");

      assert.equal(repo.lookupBlobAt("HEAD", "dir/f.txt"), txt(dir, env, ["rev-parse", "HEAD:dir/f.txt"]));
      assert.equal(repo.lookupBlobAt("HEAD", "a.txt"), txt(dir, env, ["rev-parse", "HEAD:a.txt"]));
      assert.equal(repo.lookupBlobAt("HEAD~1", "a.txt"), txt(dir, env, ["rev-parse", "HEAD~1:a.txt"]));
      assert.equal(repo.lookupBlobAt("HEAD", "missing.txt"), null);

      const realLs = txt(dir, env, ["ls-tree", "-r", "HEAD"]);
      const mineLs = repo
        .lsTreeRecursive("HEAD")
        .map((e) => `${e.mode} blob ${e.oid}\t${e.path}`)
        .join("\n");
      assert.equal(mineLs, realLs);

      const realNames = txt(dir, env, ["ls-tree", "-r", "--name-only", "HEAD"]);
      const mineNames = repo
        .lsTreeRecursive("HEAD")
        .map((e) => e.path)
        .join("\n");
      assert.equal(mineNames, realNames);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
