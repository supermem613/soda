import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { cliPath, makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

const skipAll = process.env.SODA_TEST_PAL !== "production" || process.platform === "win32" || !fs.existsSync(cliPath);

interface Fixture {
  root: string;
  home: string;
  repoDir: string;
  env: NodeJS.ProcessEnv;
}

function assertOk(result: { status: number; stdout: string; stderr: string }, context: string): void {
  assert.equal(result.status, 0, `${context}: ${result.stderr || result.stdout}`);
}

async function setupRepo(seed: Array<[string, string, string]> = []): Promise<Fixture> {
  const root = mkTempDir("soda-posix-exec-");
  const home = mkTempDir("soda-posix-exec-home-");
  const env = makeEnv(home);
  const repoDir = path.join(root, "repo");
  fs.mkdirSync(repoDir, { recursive: true });

  assertOk(await runGit(["init", "-b", "main"], repoDir, env), "git init");
  assertOk(await runGit(["config", "user.name", "Test User"], repoDir, env), "git config user.name");
  assertOk(await runGit(["config", "user.email", "test@example.com"], repoDir, env), "git config user.email");
  assertOk(await runGit(["config", "core.autocrlf", "false"], repoDir, env), "git config core.autocrlf");
  assertOk(await runSd(["init"], repoDir, env), "sd init");

  for (const [rel, content, message] of seed) {
    const absPath = path.join(repoDir, rel);
    fs.mkdirSync(path.dirname(absPath), { recursive: true });
    fs.writeFileSync(absPath, content);
    assertOk(await runGit(["add", rel], repoDir, env), `git add ${rel}`);
    assertOk(await runGit(["commit", "-qm", message], repoDir, env), `git commit ${message}`);
  }

  return { root, home, repoDir, env };
}

function cleanup(fx: Fixture): void {
  fs.rmSync(fx.root, { recursive: true, force: true });
  fs.rmSync(fx.home, { recursive: true, force: true });
}

function writeFile(repoDir: string, rel: string, content: string): void {
  const absPath = path.join(repoDir, rel);
  fs.mkdirSync(path.dirname(absPath), { recursive: true });
  fs.writeFileSync(absPath, content);
}

async function initRemoteWorktree(repoDir: string, env: NodeJS.ProcessEnv, remote: string, branch: string): Promise<string> {
  const cwd = path.join(repoDir, "remote-worktree");
  fs.mkdirSync(cwd, { recursive: true });
  assertOk(await runGit(["init", "-b", "main"], cwd, env), "git init remote worktree");
  assertOk(await runGit(["remote", "add", "origin", remote], cwd, env), "git remote add");
  assertOk(await runGit(["fetch", "-q", "origin", branch], cwd, env), "git fetch");
  const fetched = (await runGit(["rev-parse", "FETCH_HEAD"], cwd, env)).stdout.trim();
  assert.ok(fetched, "fetch must provide a FETCH_HEAD");
  assertOk(await runGit(["reset", "--hard", fetched], cwd, env), "git reset --hard FETCH_HEAD");
  return cwd;
}

describe("POSIX exec-bit real interop", { skip: skipAll }, () => {
  it("keeps a clean merged path opened when the user reopens it with an exec-bit-only change", async () => {
    const fx = await setupRepo([
      ["base.txt", "L1\n", "c1"],
      ["conf.txt", "orig\n", "c2"],
      ["other.txt", "x\n", "c3"],
    ]);
    try {
      assertOk(await runSd(["stream", "feature-a"], fx.repoDir, fx.env), "stream feature-a");
      writeFile(fx.repoDir, "conf.txt", "AAA\n");
      assertOk(await runSd(["submit", "-d", "a edit"], fx.repoDir, fx.env), "submit a edit");

      assertOk(await runSd(["stream", "default"], fx.repoDir, fx.env), "stream default");
      assertOk(await runSd(["stream", "feature-b"], fx.repoDir, fx.env), "stream feature-b");
      writeFile(fx.repoDir, "other.txt", "BBB\n");
      assertOk(await runSd(["submit", "-d", "b edit"], fx.repoDir, fx.env), "submit b edit");

      assertOk(await runSd(["merge", "feature-a"], fx.repoDir, fx.env), "merge feature-a");
      fs.chmodSync(path.join(fx.repoDir, "conf.txt"), 0o755);
      assertOk(await runSd(["submit", "-d", "merge feature-a"], fx.repoDir, fx.env), "finalize merge");

      const opened = JSON.parse((await runSd(["opened"], fx.repoDir, fx.env)).stdout) as {
        data: { changelists: Array<{ files: Array<{ path?: string }> }> };
      };
      assert.ok(
        opened.data.changelists.flatMap((c) => c.files).some((f) => f.path === "conf.txt"),
        "an exec-bit-only reopen keeps the path opened after finalize",
      );
    } finally {
      cleanup(fx);
    }
  });

  it("preserves the accepted side's exec bit through the merge", async () => {
    const fx = await setupRepo([
      ["base.txt", "L1\n", "c1"],
      ["conf.txt", "orig\n", "c2"],
    ]);
    const tmp = mkTempDir("soda-divergence-mode-");
    try {
      const remote = path.join(tmp, "remote.git");
      assertOk(await runGit(["init", "--bare", "-b", "main", remote], fx.repoDir, fx.env), "git init bare remote");
      assertOk(await runGit(["remote", "add", "origin", remote], fx.repoDir, fx.env), "git remote add");
      assertOk(await runGit(["push", "-q", "origin", "main"], fx.repoDir, fx.env), "git push origin main");

      assertOk(await runSd(["stream", "feature-x"], fx.repoDir, fx.env), "stream feature-x");
      assertOk(await runSd(["push", "shared"], fx.repoDir, fx.env), "push shared");
      writeFile(fx.repoDir, "conf.txt", "STREAM\n");
      fs.chmodSync(path.join(fx.repoDir, "conf.txt"), 0o755);
      assertOk(await runSd(["submit", "-d", "stream exec edit"], fx.repoDir, fx.env), "submit stream exec edit");

      const streamTip = (await runGit(["rev-parse", "refs/sd/streams/feature-x"], fx.repoDir, fx.env)).stdout.trim();
      const streamMode = (await runGit(["ls-tree", streamTip, "--", "conf.txt"], fx.repoDir, fx.env)).stdout.trim();
      assert.match(streamMode, /^100755/, "precondition: the stream side recorded the exec bit");

      const up = await initRemoteWorktree(tmp, fx.env, remote, "shared");
      assertOk(await runGit(["config", "user.email", "u@t"], up, fx.env), "git config user.email remote");
      assertOk(await runGit(["config", "user.name", "u"], up, fx.env), "git config user.name remote");
      writeFile(up, "conf.txt", "REMOTE\n");
      assertOk(await runGit(["add", "conf.txt"], up, fx.env), "git add conf.txt remote");
      assertOk(await runGit(["commit", "-qm", "remote edit"], up, fx.env), "git commit remote edit");
      assertOk(await runGit(["push", "-q", "origin", "HEAD:shared"], up, fx.env), "git push remote branch");

      assertOk(await runSd(["pull"], fx.repoDir, fx.env), "pull divergence");
      assertOk(await runSd(["resolve", "conf.txt", "--accept", "feature-x"], fx.repoDir, fx.env), "resolve accept feature-x");
      assert.notEqual(fs.statSync(path.join(fx.repoDir, "conf.txt")).mode & 0o111, 0, "accepting the exec side restores the worktree exec bit");

      assertOk(await runSd(["submit", "-d", "merge"], fx.repoDir, fx.env), "submit merge after resolve");
      const newTip = (await runGit(["rev-parse", "refs/sd/streams/feature-x"], fx.repoDir, fx.env)).stdout.trim();
      const mergedMode = (await runGit(["ls-tree", newTip, "--", "conf.txt"], fx.repoDir, fx.env)).stdout.trim();
      assert.match(mergedMode, /^100755/, "the finalized merge commit keeps the accepted side's exec bit");
    } finally {
      cleanup(fx);
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  });

  it("does not auto-apply a byte-identical resolution when the exec bit differs", async () => {
    const fx = await setupRepo([
      ["base.txt", "L1\n", "c1"],
      ["conf.txt", "orig\n", "c2"],
      ["conf2.txt", "orig\n", "c3"],
    ]);
    try {
      assertOk(await runSd(["stream", "feature-a"], fx.repoDir, fx.env), "stream feature-a");
      writeFile(fx.repoDir, "conf.txt", "AAA\n");
      assertOk(await runSd(["submit", "-d", "a edit"], fx.repoDir, fx.env), "submit a edit");

      assertOk(await runSd(["stream", "default"], fx.repoDir, fx.env), "stream default");
      assertOk(await runSd(["stream", "feature-b"], fx.repoDir, fx.env), "stream feature-b");
      writeFile(fx.repoDir, "conf.txt", "BBB\n");
      assertOk(await runSd(["submit", "-d", "b edit"], fx.repoDir, fx.env), "submit b edit");

      assertOk(await runSd(["merge", "feature-a"], fx.repoDir, fx.env), "merge feature-a during cache teach");
      assertOk(await runSd(["resolve", "conf.txt", "--accept", "feature-a"], fx.repoDir, fx.env), "resolve conf.txt with feature-a");
      assertOk(await runSd(["submit", "-d", "merge a"], fx.repoDir, fx.env), "submit cache resolution");

      assertOk(await runSd(["stream", "default"], fx.repoDir, fx.env), "stream default for feature-c");
      assertOk(await runSd(["stream", "feature-c"], fx.repoDir, fx.env), "stream feature-c");
      writeFile(fx.repoDir, "conf2.txt", "AAA\n");
      fs.chmodSync(path.join(fx.repoDir, "conf2.txt"), 0o755);
      assertOk(await runSd(["submit", "-d", "c edit"], fx.repoDir, fx.env), "submit c edit");

      assertOk(await runSd(["stream", "default"], fx.repoDir, fx.env), "stream default for feature-d");
      assertOk(await runSd(["stream", "feature-d"], fx.repoDir, fx.env), "stream feature-d");
      writeFile(fx.repoDir, "conf2.txt", "BBB\n");
      fs.chmodSync(path.join(fx.repoDir, "conf2.txt"), 0o755);
      assertOk(await runSd(["submit", "-d", "d edit"], fx.repoDir, fx.env), "submit d edit");

      assertOk(await runSd(["merge", "feature-c"], fx.repoDir, fx.env), "merge feature-c for recurring conflict");
      const conflicts = JSON.parse((await runSd(["conflicts"], fx.repoDir, fx.env)).stdout) as { data: Array<{ path?: string }> };
      assert.equal(conflicts.data.filter((c) => c.path === "conf2.txt").length, 1, "a byte-identical but exec-bit-different conflict is not auto-resolved by the 100644 cache entry");
      const markered = fs.readFileSync(path.join(fx.repoDir, "conf2.txt"), "utf8");
      assert.equal((markered.match(/<{7}/g) ?? []).length, 1, "the recurrence materializes real markers");
    } finally {
      cleanup(fx);
    }
  });

  it("preserves executable bit on POSIX", async () => {
    const fx = await setupRepo([["a.txt", "a\n", "c1"]]);
    try {
      writeFile(fx.repoDir, "run.sh", "#!/bin/sh\necho hi\n");
      fs.chmodSync(path.join(fx.repoDir, "run.sh"), 0o755);
      assertOk(await runSd(["submit", "-d", "exec"], fx.repoDir, fx.env), "submit exec-bit file");

      const mode = (await runGit(["ls-tree", "HEAD", "run.sh"], fx.repoDir, fx.env)).stdout.trim().split(/\s+/)[0];
      assert.equal(mode, "100755", `expected 100755, got ${mode}`);
    } finally {
      cleanup(fx);
    }
  });
});
