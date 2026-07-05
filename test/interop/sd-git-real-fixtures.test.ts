import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "./support/real-interop.js";

type ProcessResult = {
  status: number;
  stdout: string;
  stderr: string;
};

type RepoHarness = {
  git: (args: string[]) => Promise<ProcessResult>;
  sd: (args: string[]) => Promise<ProcessResult>;
  writeFile: (relPath: string, content: string) => void;
  destroy: () => void;
};

function writeRepoFile(root: string, relPath: string, content: string): void {
  const fullPath = join(root, relPath);
  mkdirSync(dirname(fullPath), { recursive: true });
  writeFileSync(fullPath, content);
}

async function createRepo(seed: Array<[string, string, string]> = []): Promise<RepoHarness> {
  const repoRoot = mkTempDir("soda-real-fixture-repo-");
  const home = mkTempDir("soda-real-fixture-home-");
  const env = makeEnv(home);

  // These helpers drive trusted setup plumbing (commit, reset, gc) against
  // repos that sd later bootstraps with the git interlock. Raw ref-updating git
  // would trip the interlock hooks, so setup git carries the same allow flag
  // sd uses for its own git. The interlock's block on real user git is covered
  // by git-interlock.test.ts, which calls runGit without this flag.
  const git = async (args: string[]) => runGit(["-c", "soda.gitInterlock.allow=true", ...args], repoRoot, env);
  const sd = async (args: string[]) => runSd(args, repoRoot, env);

  await git(["init"]);
  await git(["config", "user.name", "Test User"]);
  await git(["config", "user.email", "test@example.com"]);
  await git(["checkout", "-b", "main"]);

  for (const [relPath, content, message] of seed) {
    writeRepoFile(repoRoot, relPath, content);
    await git(["add", relPath]);
    await git(["commit", "-qm", message]);
  }

  const init = await runSd(["init"], repoRoot, env);
  assert.equal(init.status, 0, `sd init failed: ${init.stderr || init.stdout}`);

  return {
    git,
    sd,
    writeFile: (relPath, content) => {
      writeRepoFile(repoRoot, relPath, content);
    },
    destroy: () => {
      rmSync(repoRoot, { recursive: true, force: true });
      rmSync(home, { recursive: true, force: true });
    },
  };
}

function json(res: ProcessResult): { error?: string } {
  return JSON.parse(res.stdout);
}

async function seedAndSubmit(repo: RepoHarness, rel: string, content: string, desc: string): Promise<string> {
  repo.writeFile(rel, content);
  const sub = await repo.sd(["submit", "-d", desc]);
  assert.equal(sub.status, 0, sub.stderr);
  return (JSON.parse(sub.stdout).data[0] as { cl: string }).cl;
}

if (process.env.SODA_TEST_PAL === "production") {
  describe("sd revert / real-git fixtures", () => {
    it("merge commit (multiple parents) is rejected", async () => {
      const repo = await createRepo([["a.txt", "a\n", "c1"]]);
      try {
        await repo.git(["checkout", "-b", "feature"]);
        repo.writeFile("b.txt", "b\n");
        await repo.git(["add", "b.txt"]);
        await repo.git(["commit", "-qm", "feat"]);
        await repo.git(["checkout", "main"]);
        await repo.git(["merge", "--no-ff", "-m", "merge", "feature"]);
        const mergeSha = (await repo.git(["rev-parse", "HEAD"])).stdout.trim();
        const revert = await repo.sd(["revert", mergeSha]);
        assert.notEqual(revert.status, 0);
        assert.match(json(revert).error ?? "", /merge|multiple parents/i);
      } finally {
        repo.destroy();
      }
    });

    it("stale sha (commit no longer in git) → clean error, not crash", async () => {
      const repo = await createRepo([["a.txt", "a\n", "c1"]]);
      try {
        const cl = await seedAndSubmit(repo, "a.txt", "b\n", "real");
        const sha = (await repo.git(["rev-parse", "HEAD"])).stdout.trim();
        await repo.git(["reset", "--hard", "HEAD~1"]);
        await repo.git(["reflog", "expire", "--expire=now", "--all"]);
        await repo.git(["gc", "--prune=now", "--quiet"]);
        const revert = await repo.sd(["revert", cl || sha]);
        assert.notEqual(revert.status, 0);
        assert.match(json(revert).error ?? "", /not found|missing|unknown|object|not opened/i, `expected stale-sha error, got: ${revert.stdout}`);
      } finally {
        repo.destroy();
      }
    });
  });

  describe("shelf / exec mode", () => {
    it("preserves the executable bit through shelf save and restore", async () => {
      const repo = await createRepo([["script.sh", "#!/bin/sh\necho hi\n", "first"]]);
      try {
        await repo.git(["update-index", "--chmod=+x", "script.sh"]);
        await repo.git(["commit", "-qm", "chmod +x"]);

        await repo.sd(["change", "shelf-src"]);
        repo.writeFile("script.sh", "#!/bin/sh\necho changed\n");
        await repo.sd(["reopen", "script.sh", "-c", "shelf-src"]);
        const sh = await repo.sd(["shelf", "save", "shelf-src"]);
        assert.equal(sh.status, 0, sh.stderr);

        await repo.sd(["revert", "script.sh"]);
        await repo.git(["checkout", "--", "script.sh"]);

        await repo.sd(["change", "shelf-dst"]);
        const u = await repo.sd(["shelf", "restore", "shelf-src", "-c", "shelf-dst"]);
        assert.equal(u.status, 0, u.stderr);
        await repo.git(["add", "script.sh"]);
        const mode = (await repo.git(["ls-files", "-s", "script.sh"])).stdout.split(/\s+/)[0];
        assert.equal(mode, "100755", `exec bit lost across shelve: index mode is ${mode}, expected 100755`);
      } finally {
        repo.destroy();
      }
    });
  });
}
