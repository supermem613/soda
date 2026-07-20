import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import os from "node:os";
import { resolveRefViaFs } from "../../src/git/head.js";

const SHA_A = "deadbeef".padEnd(40, "0");
const SHA_B = "feedface".padEnd(40, "0");
const SHA_WT = "badc0ffee".padEnd(40, "0");

describe("git/head / resolveRefViaFs", () => {
  it("resolves a loose ref to its sha via fs", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-reffs-loose-"));
    try {
      fs.mkdirSync(path.join(dir, ".git", "refs", "heads"), { recursive: true });
      fs.writeFileSync(path.join(dir, ".git", "refs", "heads", "main"), SHA_A + "\n");
      assert.equal(resolveRefViaFs(dir, "refs/heads/main"), SHA_A);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("resolves a ref from packed-refs when no loose file exists", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-reffs-packed-"));
    try {
      fs.mkdirSync(path.join(dir, ".git", "refs", "heads"), { recursive: true });
      fs.writeFileSync(
        path.join(dir, ".git", "packed-refs"),
        "# pack-refs with: peeled fully-peeled sorted\n" + `${SHA_B} refs/heads/main\n`,
      );
      assert.equal(resolveRefViaFs(dir, "refs/heads/main"), SHA_B);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("resolves a branch ref from the common git dir in a linked worktree", () => {
    const mainGit = fs.mkdtempSync(path.join(os.tmpdir(), "soda-reffs-main-"));
    const worktreeGit = fs.mkdtempSync(path.join(os.tmpdir(), "soda-reffs-wtgit-"));
    const worktree = fs.mkdtempSync(path.join(os.tmpdir(), "soda-reffs-wt-"));
    try {
      fs.mkdirSync(path.join(mainGit, "refs", "heads"), { recursive: true });
      fs.writeFileSync(path.join(mainGit, "refs", "heads", "feature"), SHA_WT + "\n");
      fs.writeFileSync(path.join(worktreeGit, "HEAD"), "ref: refs/heads/feature\n");
      fs.writeFileSync(path.join(worktreeGit, "commondir"), mainGit + "\n");
      fs.writeFileSync(path.join(worktree, ".git"), `gitdir: ${worktreeGit}\n`);
      assert.equal(resolveRefViaFs(worktree, "refs/heads/feature"), SHA_WT);
    } finally {
      fs.rmSync(mainGit, { recursive: true, force: true });
      fs.rmSync(worktreeGit, { recursive: true, force: true });
      fs.rmSync(worktree, { recursive: true, force: true });
    }
  });

  it("returns null for a missing ref so the caller can fall back to git", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-reffs-missing-"));
    try {
      fs.mkdirSync(path.join(dir, ".git", "refs", "heads"), { recursive: true });
      assert.equal(resolveRefViaFs(dir, "refs/heads/vanish"), null);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("returns null for a symbolic (non-sha) ref so the caller can fall back to git", () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "soda-reffs-symbolic-"));
    try {
      fs.mkdirSync(path.join(dir, ".git", "refs", "heads"), { recursive: true });
      fs.writeFileSync(path.join(dir, ".git", "refs", "heads", "main"), "ref: refs/heads/other\n");
      assert.equal(resolveRefViaFs(dir, "refs/heads/main"), null);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });
});
