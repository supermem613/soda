import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { readHeadDirect, worktreeName, resolveGitDir, resolveRefDirect } from "../../src/git/head.js";

function tmpRepo(): string {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-head-"));
  fs.mkdirSync(path.join(dir, ".git", "refs", "heads"), { recursive: true });
  fs.writeFileSync(path.join(dir, ".git", "HEAD"), "ref: refs/heads/main\n");
  fs.writeFileSync(path.join(dir, ".git", "refs", "heads", "main"), "deadbeef".padEnd(40, "0") + "\n");
  return dir;
}

describe("git/head direct parsing", () => {
  it("readHeadDirect parses ref + loose ref", () => {
    const dir = tmpRepo();
    try {
      const r = readHeadDirect(dir);
      assert.equal(r.ref, "refs/heads/main");
      assert.equal(r.sha, "deadbeef".padEnd(40, "0"));
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("readHeadDirect handles detached HEAD", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-head-detached-"));
    fs.mkdirSync(path.join(dir, ".git"));
    fs.writeFileSync(path.join(dir, ".git", "HEAD"), "cafebabe".padEnd(40, "0") + "\n");
    try {
      const r = readHeadDirect(dir);
      assert.equal(r.ref, null);
      assert.equal(r.sha, "cafebabe".padEnd(40, "0"));
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("readHeadDirect resolves worktree branch refs from the common git dir", () => {
    const mainGit = fs.mkdtempSync(path.join(os.tmpdir(), "soda-main-git-"));
    const worktreeGit = fs.mkdtempSync(path.join(os.tmpdir(), "soda-worktree-git-"));
    const worktree = fs.mkdtempSync(path.join(os.tmpdir(), "soda-worktree-"));
    try {
      fs.mkdirSync(path.join(mainGit, "refs", "heads"), { recursive: true });
      fs.writeFileSync(path.join(mainGit, "refs", "heads", "feature"), "badc0ffee".padEnd(40, "0") + "\n");
      fs.writeFileSync(path.join(worktreeGit, "HEAD"), "ref: refs/heads/feature\n");
      fs.writeFileSync(path.join(worktreeGit, "commondir"), mainGit + "\n");
      fs.writeFileSync(path.join(worktree, ".git"), `gitdir: ${worktreeGit}\n`);

      const r = readHeadDirect(worktree);
      assert.equal(r.ref, "refs/heads/feature");
      assert.equal(r.sha, "badc0ffee".padEnd(40, "0"));
    } finally {
      fs.rmSync(mainGit, { recursive: true, force: true });
      fs.rmSync(worktreeGit, { recursive: true, force: true });
      fs.rmSync(worktree, { recursive: true, force: true });
    }
  });

  it("worktreeName is 'main' for primary worktree", () => {
    const dir = tmpRepo();
    try {
      assert.equal(worktreeName(dir), "main");
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("resolveRefDirect falls back to packed-refs", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-packed-"));
    fs.mkdirSync(path.join(dir, ".git"));
    fs.writeFileSync(path.join(dir, ".git", "HEAD"), "ref: refs/heads/main\n");
    fs.writeFileSync(
      path.join(dir, ".git", "packed-refs"),
      "# pack-refs with: peeled fully-peeled sorted\n" + "feedface".padEnd(40, "0") + " refs/heads/main\n",
    );
    try {
      const sha = resolveRefDirect(resolveGitDir(dir), "refs/heads/main");
      assert.equal(sha, "feedface".padEnd(40, "0"));
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
