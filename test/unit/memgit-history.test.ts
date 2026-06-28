import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { MemGitRepo } from "../../src/platform/memgit/repo.js";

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
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "memgit-hist-")));
  assert.equal(spawnSync("git", ["init", "-q", dir], { env: gitEnv(dir) }).status, 0);
  return dir;
}

function txt(dir: string, env: NodeJS.ProcessEnv, args: string[], input?: Buffer): string {
  const r = spawnSync("git", args, { cwd: dir, env, input });
  assert.equal(r.status, 0, `git ${args.join(" ")}: ${r.stderr?.toString()}`);
  return (r.stdout ?? Buffer.alloc(0)).toString("utf8").trim();
}

describe("MemGitRepo history reads match real git", () => {
  it("ancestry, merge-base, and rev-list counts match git on a diamond", () => {
    const dir = mkRepo();
    try {
      const env = gitEnv(dir);
      const blob = txt(dir, env, ["hash-object", "-w", "--stdin"], Buffer.from("x\n"));
      const tree = txt(dir, env, ["mktree"], Buffer.from(`100644 blob ${blob}\tf.txt\n`));
      const repo = new MemGitRepo();

      const commit = (parents: string[], msg: string): string => {
        const args = ["commit-tree", tree];
        for (const p of parents) {
          args.push("-p", p);
        }
        args.push("-m", msg);
        const oid = txt(dir, env, args);
        const body = spawnSync("git", ["cat-file", "commit", oid], { cwd: dir, env }).stdout;
        assert.equal(repo.writeObject("commit", body), oid, "mirror oid mismatch");
        return oid;
      };

      // A -> B -> C
      //        \-> D , and M merges C + D
      const a = commit([], "A");
      const b = commit([a], "B");
      const c = commit([b], "C");
      const d = commit([b], "D");
      const m = commit([c, d], "M");

      assert.equal(repo.isAncestor(a, c), true);
      assert.equal(repo.isAncestor(c, a), false);
      assert.equal(repo.isAncestor(b, m), true);

      // merge-base C D == B (verify against git)
      const realBase = txt(dir, env, ["merge-base", c, d]);
      assert.equal(repo.mergeBase(c, d), realBase);
      assert.equal(repo.mergeBase(c, d), b);

      // rev-list B..M --count
      const realCount = Number(txt(dir, env, ["rev-list", `${b}..${m}`, "--count"]));
      assert.equal(repo.revListCount(b, m), realCount);
      assert.equal(repo.revListCount(b, m), 3);

      // rev-list M --count
      assert.equal(repo.countReachable(m), Number(txt(dir, env, ["rev-list", m, "--count"])));

      // root commit
      const realRoot = txt(dir, env, ["rev-list", "--max-parents=0", m]);
      assert.equal(repo.rootCommits(m).join("\n"), realRoot);
      assert.equal(repo.rootCommits(m)[0], a);

      // is-ancestor via git --is-ancestor exit code
      assert.equal(
        spawnSync("git", ["merge-base", "--is-ancestor", a, m], { cwd: dir, env }).status,
        repo.isAncestor(a, m) ? 0 : 1,
      );
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
