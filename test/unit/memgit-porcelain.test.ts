import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { MemGitBackend } from "../../src/platform/memgit/backend.js";

function gitEnv(dir: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    GIT_CONFIG_GLOBAL: path.join(dir, "noglobal"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
    GIT_AUTHOR_NAME: "tester",
    GIT_AUTHOR_EMAIL: "t@t",
    GIT_COMMITTER_NAME: "tester",
    GIT_COMMITTER_EMAIL: "t@t",
  };
}

function realGit(dir: string, args: string[]): string {
  const r = spawnSync("git", args, { cwd: dir, env: gitEnv(dir) });
  assert.equal(r.status, 0, `git ${args.join(" ")}: ${r.stderr?.toString()}`);
  return (r.stdout ?? Buffer.alloc(0)).toString("utf8");
}

describe("MemGitBackend porcelain matches real git on a seeded repo", () => {
  it("init/add/commit produces the same tree, listing, content, branch, and history", () => {
    const realDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "porc-real-")));
    const memDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "porc-mem-")));
    try {
      const be = new MemGitBackend();
      const seed: Array<[string, string, string]> = [
        ["a.txt", "alpha\n", "first"],
        ["dir/b.txt", "bravo\n", "second"],
        ["a.txt", "alpha2\n", "third"],
      ];

      // Real git path.
      assert.equal(spawnSync("git", ["init", "-q", "-b", "main", realDir], { env: gitEnv(realDir) }).status, 0);
      // Backend path: init + identical config.
      be.run(["init"], { cwd: memDir });
      be.run(["config", "--local", "user.name", "tester"], { cwd: memDir });
      be.run(["config", "--local", "user.email", "t@t"], { cwd: memDir });

      for (const [rel, content, msg] of seed) {
        for (const dir of [realDir, memDir]) {
          const abs = path.join(dir, rel);
          fs.mkdirSync(path.dirname(abs), { recursive: true });
          fs.writeFileSync(abs, content);
        }
        realGit(realDir, ["add", rel]);
        realGit(realDir, ["commit", "-qm", msg]);
        be.run(["add", rel], { cwd: memDir });
        be.run(["commit", "-qm", msg], { cwd: memDir });
      }

      // Deterministic cross-checks (commit oids differ by timestamp; trees match).
      const realTree = realGit(realDir, ["rev-parse", "HEAD^{tree}"]).trim();
      const memTree = be.run(["rev-parse", "HEAD^{tree}"], { cwd: memDir }).stdout.toString().trim();
      assert.equal(memTree, realTree, "HEAD tree mismatch");

      const realLs = realGit(realDir, ["ls-tree", "-r", "HEAD"]).trim();
      const memLs = be.run(["ls-tree", "-r", "HEAD"], { cwd: memDir }).stdout.toString().trim();
      assert.equal(memLs, realLs, "ls-tree mismatch");

      const realShow = realGit(realDir, ["show", "HEAD:a.txt"]);
      const memShow = be.run(["show", "HEAD:a.txt"], { cwd: memDir }).stdout.toString();
      assert.equal(memShow, realShow, "show HEAD:a.txt mismatch");
      assert.equal(memShow, "alpha2\n");

      const realBranch = realGit(realDir, ["symbolic-ref", "--short", "HEAD"]).trim();
      const memBranch = be.run(["symbolic-ref", "--short", "HEAD"], { cwd: memDir }).stdout.toString().trim();
      assert.equal(memBranch, realBranch);
      assert.equal(memBranch, "main");

      // History length + subjects.
      const realCount = realGit(realDir, ["rev-list", "HEAD", "--count"]).trim();
      const memCount = be.run(["rev-list", "HEAD", "--count"], { cwd: memDir }).stdout.toString().trim();
      assert.equal(memCount, realCount);
      assert.equal(memCount, "3");

      const realSubjects = realGit(realDir, ["log", "--format=%s"]).trim();
      const memSubjects = be
        .run(["log", "--oneline"], { cwd: memDir })
        .stdout.toString()
        .trim()
        .split("\n")
        .map((l) => l.split(" ").slice(1).join(" "))
        .join("\n");
      assert.equal(memSubjects, realSubjects, "log subjects mismatch");
    } finally {
      fs.rmSync(realDir, { recursive: true, force: true });
      fs.rmSync(memDir, { recursive: true, force: true });
    }
  });

  it("a deletion staged with add removes the path from the next tree", () => {
    const realDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "porc-del-real-")));
    const memDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "porc-del-mem-")));
    try {
      const be = new MemGitBackend();
      assert.equal(spawnSync("git", ["init", "-q", "-b", "main", realDir], { env: gitEnv(realDir) }).status, 0);
      be.run(["init"], { cwd: memDir });
      for (const dir of [realDir, memDir]) {
        fs.writeFileSync(path.join(dir, "keep.txt"), "k\n");
        fs.writeFileSync(path.join(dir, "drop.txt"), "d\n");
      }
      realGit(realDir, ["add", "-A"]);
      realGit(realDir, ["commit", "-qm", "both"]);
      be.run(["add", "-A"], { cwd: memDir });
      be.run(["commit", "-qm", "both"], { cwd: memDir });

      for (const dir of [realDir, memDir]) {
        fs.rmSync(path.join(dir, "drop.txt"));
      }
      realGit(realDir, ["add", "drop.txt"]);
      realGit(realDir, ["commit", "-qm", "drop"]);
      be.run(["add", "drop.txt"], { cwd: memDir });
      be.run(["commit", "-qm", "drop"], { cwd: memDir });

      assert.equal(
        be.run(["rev-parse", "HEAD^{tree}"], { cwd: memDir }).stdout.toString().trim(),
        realGit(realDir, ["rev-parse", "HEAD^{tree}"]).trim(),
      );
    } finally {
      fs.rmSync(realDir, { recursive: true, force: true });
      fs.rmSync(memDir, { recursive: true, force: true });
    }
  });
});
