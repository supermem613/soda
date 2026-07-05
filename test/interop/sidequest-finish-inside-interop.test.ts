// Sidequest finish-from-inside origin-worktree sync — the real-git executable
// spec. A finish run from INSIDE the sidequest folds at the ref level
// (object-level merge + CAS advance of the origin ref), then syncs the origin
// worktree to the fold in the same process with real `git diff`/`git reset`.
// It must never leave the origin worktree stale for a later command to fix,
// because that later command may run an older sd binary with no reconciler; a
// stale worktree would surface as a reverse diff whose submit folds the merge
// back out.
//
// REAL-filesystem interop test: drives the built sd binary against real git
// worktrees. It deliberately does NOT import the e2e harness (which forces the
// in-memory PAL); the point is to validate the real-git primitives the gate uses.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

interface Fixture {
  root: string;
  home: string;
  repoDir: string;
  sqRoot: string;
  env: NodeJS.ProcessEnv;
}

/** Build a real git repo (one `v1` commit on `main`) with a sandboxed HOME. */
async function setupRepo(): Promise<Fixture> {
  const root = mkTempDir("soda-sq-inside-");
  const home = mkTempDir("soda-sq-inside-home-");
  const env = makeEnv(home);
  const repoDir = path.join(root, "repo");
  const sqRoot = path.join(root, "sidequests");
  fs.mkdirSync(repoDir, { recursive: true });

  assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "git init");
  assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0, "git config name");
  assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0, "git config email");
  assert.equal((await runGit(["config", "core.autocrlf", "false"], repoDir, env)).status, 0, "git config autocrlf");
  fs.writeFileSync(path.join(repoDir, "app.txt"), "v1\n");
  assert.equal((await runGit(["add", "app.txt"], repoDir, env)).status, 0, "git add");
  assert.equal((await runGit(["commit", "-m", "c1"], repoDir, env)).status, 0, "git commit");

  assert.equal((await runSd(["init"], repoDir, env)).status, 0, "sd init");

  return { root, home, repoDir, sqRoot, env };
}

function cleanup(fx: Fixture): void {
  fs.rmSync(fx.root, { recursive: true, force: true });
  fs.rmSync(fx.home, { recursive: true, force: true });
}

describe("sd sidequest — finish from inside syncs the origin worktree (real git)", () => {
  it("syncs the origin checkout to the fold within finish itself, then stays clean for follow-up commands", async () => {
    const fx = await setupRepo();
    const { repoDir, sqRoot, env } = fx;
    try {
      const originBefore = (await runGit(["rev-parse", "HEAD"], repoDir, env)).stdout.trim();

      const start = await runSd(["sidequest", "start", "feat", "--root", sqRoot], repoDir, env);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "feature.txt"), "sidequest\n");
      assert.equal((await runSd(["submit", "-d", "feat work"], sqPath, env)).status, 0, "submit in sidequest");

      // Finish FROM INSIDE the sidequest folds at the ref level. Finish must sync
      // the origin worktree at repoDir to the fold on its own, in this process.
      const finish = await runSd(["sidequest", "finish", "feat"], sqPath, env);
      assert.equal(finish.status, 0, `finish from inside failed: ${finish.stderr || finish.stdout}`);
      const mergeCommit = JSON.parse(finish.stdout).data[0].commit as string;
      assert.equal(
        (await runGit(["rev-parse", "HEAD"], repoDir, env)).stdout.trim(),
        mergeCommit,
        "the origin ref advanced to the fold",
      );
      assert.notEqual(mergeCommit, originBefore, "the fold is a new commit");

      // Assert with raw git ONLY, with no intervening sd command. In the incident
      // the follow-up origin command ran an older sd binary with no reconciler, so
      // a deferred sync never happened and the stale files surfaced as a reverse
      // diff of opened files that a submit would fold back out. Finish itself must
      // leave the worktree clean against the fold.
      const status = (await runGit(["status", "--porcelain"], repoDir, env)).stdout.trim();
      assert.equal(status, "", "finish itself leaves the origin worktree clean against the fold");
      assert.ok(fs.existsSync(path.join(repoDir, "feature.txt")), "the origin worktree holds the folded-in file after finish");
      assert.equal(fs.readFileSync(path.join(repoDir, "feature.txt"), "utf8"), "sidequest\n", "the folded content is on disk after finish");
      assert.equal(fs.readFileSync(path.join(repoDir, "app.txt"), "utf8"), "v1\n", "the pre-existing file is intact");

      // A follow-up origin command sees the already-synced worktree: no opened files.
      const opened = await runSd(["opened"], repoDir, env);
      assert.equal(opened.status, 0, `opened in the origin worktree failed: ${opened.stderr || opened.stdout}`);
      const openedData = (JSON.parse(opened.stdout) as { data: { changelists?: Array<{ files?: unknown[] }> } }).data;
      const openedFileCount = (openedData.changelists ?? []).reduce((n, cl) => n + (cl.files?.length ?? 0), 0);
      assert.equal(openedFileCount, 0, "the synced origin worktree reports no opened files, matching the fold");
    } finally {
      cleanup(fx);
    }
  });
});
