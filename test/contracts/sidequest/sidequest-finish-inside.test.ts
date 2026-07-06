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
import { makeEnv, mkTempDir, runGit, runSd } from "../../interop/support/real-interop.js";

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

/** Read the global sidequest registry JSON (`~/.sd/sidequests.json`). */
function readRegistry(home: string): {
  sidequests: Record<string, { name: string; path: string; state: string; mergedCommit?: string | null }>;
} {
  return JSON.parse(fs.readFileSync(path.join(home, ".sd", "sidequests.json"), "utf8"));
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

  it("reclaims the sidequest checkout best-effort after a successful from-inside finish", async () => {
    const fx = await setupRepo();
    const { repoDir, sqRoot, home, env } = fx;
    try {
      const start = await runSd(["sidequest", "start", "feat", "--root", sqRoot], repoDir, env);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const startEntry = (JSON.parse(start.stdout) as { data: Array<{ path?: string; name?: string }> }).data[0];
      const sqPath = startEntry.path!;
      const sqName = startEntry.name!;

      fs.writeFileSync(path.join(sqPath, "feature.txt"), "sidequest\n");
      assert.equal((await runSd(["submit", "-d", "feat work"], sqPath, env)).status, 0, "submit in sidequest");
      assert.ok(fs.existsSync(path.join(sqPath, "feature.txt")), "the sidequest checkout holds work before finish");

      // Finish FROM INSIDE folds at the ref level, then reclaims the checkout
      // best-effort: `git worktree remove --force` empties the sidequest worktree.
      // The command must still succeed (reclaim is best-effort, never fails the
      // fold), and the origin must hold the fold.
      const finish = await runSd(["sidequest", "finish", "feat"], sqPath, env);
      assert.equal(finish.status, 0, `finish from inside failed: ${finish.stderr || finish.stdout}`);
      const mergeCommit = JSON.parse(finish.stdout).data[0].commit as string;
      assert.equal(
        (await runGit(["rev-parse", "HEAD"], repoDir, env)).stdout.trim(),
        mergeCommit,
        "the origin ref advanced to the fold",
      );

      // The reclaim is the point of this test: after finish the sidequest's
      // heavy checkout is emptied to reclaim disk, while the directory itself is
      // kept as a dangling orphaned husk (the process stands in it, and a later
      // sweep removes the empty shell). Its `.git` link survives so the dir stays
      // a resolvable worktree.
      assert.ok(!fs.existsSync(path.join(sqPath, "feature.txt")), "the sidequest work file is reclaimed after finish");
      assert.ok(!fs.existsSync(path.join(sqPath, "app.txt")), "the sidequest checkout is emptied after finish");
      assert.ok(fs.existsSync(sqPath), "the dangling sidequest dir is kept for a later sweep");
      assert.ok(fs.existsSync(path.join(sqPath, ".git")), "the sidequest keeps its .git link so the dir stays a resolvable worktree");

      // The finish is durably terminal: the entry is a registered orphan husk
      // recording the merge commit, reclaimed later by start/doctor.
      const entry = readRegistry(home).sidequests[sqName];
      assert.ok(entry, "the finished-from-inside sidequest is retained as a registry entry");
      assert.equal(entry!.state, "orphaned", "the from-inside finish leaves the sidequest orphaned, not active");
      assert.equal(entry!.mergedCommit, mergeCommit, "the orphaned entry records the fold merge commit");

      // "Cleaned up later": starting a new sidequest sweeps this repo's orphaned
      // husks, so the hollowed dangling dir is removed and its entry dropped.
      const nextStart = await runSd(["sidequest", "start", "next", "--root", sqRoot], repoDir, env);
      assert.equal(nextStart.status, 0, `next start failed: ${nextStart.stderr || nextStart.stdout}`);
      assert.ok(!fs.existsSync(sqPath), "the next sidequest start reclaims the hollowed dangling dir");
      assert.equal(readRegistry(home).sidequests[sqName], undefined, "the reclaimed husk's registry entry is dropped");
    } finally {
      cleanup(fx);
    }
  });

  it("reports a hollowed orphaned husk as a terminal husk, not phantom deletions", async () => {
    const fx = await setupRepo();
    const { repoDir, sqRoot, env } = fx;
    try {
      const start = await runSd(["sidequest", "start", "feat", "--root", sqRoot], repoDir, env);
      assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      fs.writeFileSync(path.join(sqPath, "feature.txt"), "sidequest\n");
      assert.equal((await runSd(["submit", "-d", "feat work"], sqPath, env)).status, 0, "submit in sidequest");

      const finish = await runSd(["sidequest", "finish", "feat"], sqPath, env);
      assert.equal(finish.status, 0, `finish from inside failed: ${finish.stderr || finish.stdout}`);
      const mergeCommit = JSON.parse(finish.stdout).data[0].commit as string;

      // The hollowed worktree keeps `.git` with a full HEAD but an empty tree.
      // An orphaned sidequest is terminal, so `sd status` from inside must present
      // it for what it is: a finished sidequest awaiting reclaim, carrying its full
      // sidequest state, not a live-workspace snapshot.
      const status = await runSd(["status"], sqPath, env);
      assert.equal(status.status, 0, `status from inside the husk failed: ${status.stderr || status.stdout}`);
      const summary = (JSON.parse(status.stdout) as { data: { summary: Record<string, unknown> } }).data.summary;
      assert.equal(summary.terminal, true, "status marks the husk as a terminal worktree");
      assert.equal(summary.clean, true, "the terminal husk reports clean");
      assert.equal(summary.sidequestState, "orphaned", "status reports the terminal orphaned husk");
      assert.equal(summary.sidequestOutcome, "finished", "status reports the husk was finished");
      assert.equal(summary.sidequestName, "feat", "status reports the sidequest name");
      assert.equal(summary.sidequestStream, "feat", "status reports the sidequest stream");
      assert.equal(summary.sidequestOriginStream, "default", "status reports the sidequest origin stream");
      assert.equal(summary.mergeCommit, mergeCommit, "status reports the fold merge commit for the husk");
      assert.match(String(summary.reclaimHint), /sd doctor --fix|start a new sidequest/, "status includes a reclaim hint");

      // Auto-discovery must also yield nothing, so a `sd submit` from inside the
      // husk can never record the emptied checkout as a delete-everything commit.
      const opened = await runSd(["opened"], sqPath, env);
      assert.equal(opened.status, 0, `opened from inside the husk failed: ${opened.stderr || opened.stdout}`);
      const changelists = (JSON.parse(opened.stdout) as { data: { changelists?: Array<{ files?: unknown[] }> } }).data.changelists ?? [];
      const openedCount = changelists.reduce((n, cl) => n + (cl.files?.length ?? 0), 0);
      assert.equal(openedCount, 0, "auto-discovery yields no opened files for the terminal husk");
    } finally {
      cleanup(fx);
    }
  });
});
