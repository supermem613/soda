// sd status is the one repo-scoped command that must answer on a git repo that
// soda has never initialized: prompts, VS Code, and agents render it before the
// user has run `sd init`. On such a repo it returns a git-only degraded snapshot
// flagged `initialized: false`, and it must NEVER create the `.sd` workspace as a
// side effect. Every OTHER repo-scoped command is gated and fails loud until
// `sd init` runs. Once initialized, status reports `initialized: true` and the
// full soda snapshot. This is a real-subprocess interop test against dist/cli.js.

import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "../../interop/support/real-interop.js";

interface StatusSummary {
  initialized?: boolean;
  branch?: string | null;
  stream?: string;
  head?: string;
  opened?: number;
  clean?: boolean;
}

function parseStatus(stdout: string): { command?: string; data?: { summary?: StatusSummary; files?: Array<{ path: string }> } } {
  return JSON.parse(stdout) as { command?: string; data?: { summary?: StatusSummary; files?: Array<{ path: string }> } };
}

describe("sd status on an uninitialized (git-only) repo", () => {
  it("returns a git-only snapshot flagged initialized:false without creating .sd", async () => {
    const root = mkTempDir("soda-status-gitonly-");
    const home = mkTempDir("soda-status-gitonly-home-");
    const env = makeEnv(home);
    const repoDir = path.join(root, "repo");
    fs.mkdirSync(repoDir, { recursive: true });

    try {
      assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "git init");
      assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0);
      assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0);
      fs.writeFileSync(path.join(repoDir, "tracked.txt"), "base\n");
      assert.equal((await runGit(["add", "tracked.txt"], repoDir, env)).status, 0);
      assert.equal((await runGit(["commit", "-qm", "base"], repoDir, env)).status, 0, "base commit");

      // An uncommitted working-tree change the git-only snapshot must surface.
      fs.writeFileSync(path.join(repoDir, "tracked.txt"), "edited\n");

      const res = await runSd(["status"], repoDir, env);
      assert.equal(res.status, 0, `sd status must answer on a git-only repo: ${res.stderr || res.stdout}`);
      const payload = parseStatus(res.stdout);
      assert.equal(payload.command, "status");
      assert.equal(payload.data?.summary?.initialized, false, "git-only status is flagged initialized:false");
      assert.equal(payload.data?.summary?.branch, "main", "git-only status reports the git branch");
      assert.equal(payload.data?.summary?.stream, "default", "git-only status defaults the stream to default");
      assert.equal(payload.data?.summary?.clean, false, "the working-tree change makes the snapshot not clean");
      assert.ok(
        (payload.data?.files ?? []).some((f) => f.path === "tracked.txt"),
        `git-only status surfaces the working-tree change: ${JSON.stringify(payload.data?.files)}`,
      );

      // The read must not mint the workspace: only `sd init` (or clone/connect)
      // creates `.sd`.
      assert.equal(fs.existsSync(path.join(repoDir, ".sd")), false, "sd status must not create the .sd workspace");
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });

  it("reports initialized:true once sd init has established the workspace", async () => {
    const root = mkTempDir("soda-status-init-");
    const home = mkTempDir("soda-status-init-home-");
    const env = makeEnv(home);
    const repoDir = path.join(root, "repo");
    fs.mkdirSync(repoDir, { recursive: true });

    try {
      assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "git init");
      assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0);
      assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0);
      fs.writeFileSync(path.join(repoDir, "tracked.txt"), "base\n");
      assert.equal((await runGit(["add", "tracked.txt"], repoDir, env)).status, 0);
      assert.equal((await runGit(["commit", "-qm", "base"], repoDir, env)).status, 0, "base commit");

      assert.equal((await runSd(["init"], repoDir, env)).status, 0, "sd init");

      const res = await runSd(["status"], repoDir, env);
      assert.equal(res.status, 0, `sd status failed after init: ${res.stderr || res.stdout}`);
      const payload = parseStatus(res.stdout);
      assert.equal(payload.data?.summary?.initialized, true, "status on an initialized repo is flagged initialized:true");
      assert.ok(fs.existsSync(path.join(repoDir, ".sd")), "the workspace exists after sd init");
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});
