import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { hashBlob, buildTree, buildCommit } from "../../src/platform/memgit/objects.js";

function env(dir: string): NodeJS.ProcessEnv {
  return {
    ...process.env,
    GIT_CONFIG_GLOBAL: path.join(dir, "noglobal"),
    GIT_CONFIG_SYSTEM: process.platform === "win32" ? "NUL" : "/dev/null",
  };
}

function mkRepo(): string {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "memgit-")));
  const r = spawnSync("git", ["init", "-q", dir], { env: env(dir) });
  assert.equal(r.status, 0, r.stderr?.toString());
  return dir;
}

function git(dir: string, args: string[], input?: Buffer): string {
  const r = spawnSync("git", args, { cwd: dir, env: env(dir), input });
  assert.equal(r.status, 0, `git ${args.join(" ")}: ${r.stderr?.toString()}`);
  return (r.stdout ?? Buffer.alloc(0)).toString("utf8").trim();
}

describe("memgit object hashing matches real git", () => {
  it("blob oids match git hash-object for text, binary, and NUL content", () => {
    const dir = mkRepo();
    try {
      const contents = [
        Buffer.from(""),
        Buffer.from("hello\n"),
        Buffer.from("a\0b\nc"),
        Buffer.from([0, 1, 2, 255, 10]),
      ];
      for (const content of contents) {
        const real = git(dir, ["hash-object", "--stdin"], content);
        assert.equal(hashBlob(content), real, `blob mismatch for ${content.toString("latin1")}`);
      }
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("tree oids match git mktree (file entries, any input order)", () => {
    const dir = mkRepo();
    try {
      const aOid = git(dir, ["hash-object", "-w", "--stdin"], Buffer.from("a\n"));
      const bOid = git(dir, ["hash-object", "-w", "--stdin"], Buffer.from("bb\n"));
      const real = git(dir, ["mktree"], Buffer.from(`100644 blob ${bOid}\tb.txt\n100644 blob ${aOid}\ta.txt\n`));
      const mine = buildTree([
        { mode: "100644", name: "b.txt", oid: bOid },
        { mode: "100644", name: "a.txt", oid: aOid },
      ]).oid;
      assert.equal(mine, real);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("tree oids match git for a subdirectory (dir sorts as name+'/')", () => {
    const dir = mkRepo();
    try {
      const fileOid = git(dir, ["hash-object", "-w", "--stdin"], Buffer.from("x\n"));
      const subTree = git(dir, ["mktree"], Buffer.from(`100644 blob ${fileOid}\tnested.txt\n`));
      const real = git(dir, ["mktree"], Buffer.from(`100644 blob ${fileOid}\ta\n040000 tree ${subTree}\tsub\n`));
      const mine = buildTree([
        { mode: "100644", name: "a", oid: fileOid },
        { mode: "40000", name: "sub", oid: subTree },
      ]).oid;
      assert.equal(mine, real);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("executable + symlink entries match git", () => {
    const dir = mkRepo();
    try {
      const blob = git(dir, ["hash-object", "-w", "--stdin"], Buffer.from("#!/bin/sh\n"));
      const link = git(dir, ["hash-object", "-w", "--stdin"], Buffer.from("target.txt"));
      const real = git(
        dir,
        ["mktree"],
        Buffer.from(`100755 blob ${blob}\trun.sh\n120000 blob ${link}\tlink\n`),
      );
      const mine = buildTree([
        { mode: "100755", name: "run.sh", oid: blob },
        { mode: "120000", name: "link", oid: link },
      ]).oid;
      assert.equal(mine, real);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("commit oids match git commit-tree (root and with parent)", () => {
    const dir = mkRepo();
    try {
      const fileOid = git(dir, ["hash-object", "-w", "--stdin"], Buffer.from("hello\n"));
      const tree = git(dir, ["mktree"], Buffer.from(`100644 blob ${fileOid}\tfile.txt\n`));
      const commitEnv = {
        ...env(dir),
        GIT_AUTHOR_NAME: "Tester",
        GIT_AUTHOR_EMAIL: "t@t",
        GIT_COMMITTER_NAME: "Tester",
        GIT_COMMITTER_EMAIL: "t@t",
        GIT_AUTHOR_DATE: "1700000000 +0000",
        GIT_COMMITTER_DATE: "1700000000 +0000",
      };
      const realRoot = spawnSync("git", ["commit-tree", tree, "-m", "first commit"], {
        cwd: dir,
        env: commitEnv,
        encoding: "utf8",
      }).stdout.trim();
      const mineRoot = buildCommit({
        tree,
        parents: [],
        author: { name: "Tester", email: "t@t", when: 1700000000, tz: "+0000" },
        committer: { name: "Tester", email: "t@t", when: 1700000000, tz: "+0000" },
        message: "first commit\n",
      }).oid;
      assert.equal(mineRoot, realRoot, "root commit mismatch");

      const realChild = spawnSync(
        "git",
        ["commit-tree", tree, "-p", realRoot, "-m", "second commit"],
        { cwd: dir, env: commitEnv, encoding: "utf8" },
      ).stdout.trim();
      const mineChild = buildCommit({
        tree,
        parents: [realRoot],
        author: { name: "Tester", email: "t@t", when: 1700000000, tz: "+0000" },
        committer: { name: "Tester", email: "t@t", when: 1700000000, tz: "+0000" },
        message: "second commit\n",
      }).oid;
      assert.equal(mineChild, realChild, "child commit mismatch");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
