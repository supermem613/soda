import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { pal } from "../../../src/git/pal.js";
import { makeEnv, mkTempDir, runGit as runRealGit, runGitTrusted, runSd, type InteropResult } from "./real-interop.js";

function assertOk(result: InteropResult, label: string): void {
  assert.equal(result.status, 0, `${label} failed: ${result.stderr || result.stdout}`);
}

async function runTrustedGitText(args: string[], cwd: string, env: NodeJS.ProcessEnv): Promise<string> {
  const result = await runGitTrusted(args, cwd, env);
  assertOk(result, `git ${args.join(" ")}`);
  return result.stdout.trim();
}

async function seedSparseRepo(prefix: string): Promise<{ root: string; home: string; env: NodeJS.ProcessEnv; repoDir: string; sqRoot: string }> {
  const root = mkTempDir(prefix);
  const home = mkTempDir(`${prefix}home-`);
  const env = makeEnv(home);
  const repoDir = path.join(root, "repo");
  const sqRoot = path.join(root, "sidequests");
  fs.mkdirSync(repoDir, { recursive: true });
  fs.mkdirSync(sqRoot, { recursive: true });

  assertOk(await runRealGit(["init", "-b", "main"], repoDir, env), "git init");
  assertOk(await runRealGit(["config", "user.name", "Test User"], repoDir, env), "git config user.name");
  assertOk(await runRealGit(["config", "user.email", "test@example.com"], repoDir, env), "git config user.email");
  assertOk(await runRealGit(["config", "core.autocrlf", "false"], repoDir, env), "git config core.autocrlf");

  fs.mkdirSync(path.join(repoDir, "src"), { recursive: true });
  fs.mkdirSync(path.join(repoDir, "docs"), { recursive: true });
  fs.writeFileSync(path.join(repoDir, "src", "keep.txt"), "keep\n", "utf8");
  fs.writeFileSync(path.join(repoDir, "docs", "skip.txt"), "skip\n", "utf8");
  assertOk(await runRealGit(["add", "."], repoDir, env), "git add");
  assertOk(await runRealGit(["commit", "-m", "seed files"], repoDir, env), "git commit");
  assertOk(await runSd(["init"], repoDir, env), "sd init");

  return { root, home, env, repoDir, sqRoot };
}

describe("sparse git contracts", () => {
  it("runs sparse worktree operations against real git", async () => {
    const tempRoot = mkTempDir("sd-sparse-worktree-");
    const repoDir = path.join(tempRoot, "repo");
    const worktreeDir = path.join(tempRoot, "wt");
    const env = makeEnv(tempRoot);
    fs.mkdirSync(repoDir, { recursive: true });

    try {
      await runTrustedGitText(["init"], repoDir, env);
      await runTrustedGitText(["config", "user.name", "Test User"], repoDir, env);
      await runTrustedGitText(["config", "user.email", "test@example.com"], repoDir, env);

      fs.mkdirSync(path.join(repoDir, "src"), { recursive: true });
      fs.mkdirSync(path.join(repoDir, "docs"), { recursive: true });
      fs.writeFileSync(path.join(repoDir, "src", "keep.txt"), "keep\n", "utf8");
      fs.writeFileSync(path.join(repoDir, "docs", "skip.txt"), "skip\n", "utf8");
      await runTrustedGitText(["add", "."], repoDir, env);
      await runTrustedGitText(["commit", "-m", "add files"], repoDir, env);

      const head = await runTrustedGitText(["rev-parse", "HEAD"], repoDir, env);
      const addResult = pal.worktree.addNoCheckout(worktreeDir, head, repoDir);
      assert.equal(addResult.status, 0, addResult.stderr);

      const initResult = pal.worktree.sparseCheckoutInitCone(worktreeDir);
      assert.equal(initResult.status, 0, initResult.stderr);

      const setResult = pal.worktree.sparseCheckoutSet(["src"], worktreeDir);
      assert.equal(setResult.status, 0, setResult.stderr);

      assert.equal(fs.existsSync(path.join(worktreeDir, "src", "keep.txt")), true);
      assert.equal(fs.existsSync(path.join(worktreeDir, "docs", "skip.txt")), false);
    } finally {
      fs.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("starts sparse sidequests and rejects invalid sparse paths against real git", async () => {
    const seeded = await seedSparseRepo("soda-sq-sparse-");
    try {
      const start = await runSd(["sidequest", "start", "sparse-demo", "--root", seeded.sqRoot, "--sparse", "src"], seeded.repoDir, seeded.env);
      assertOk(start, "sparse sidequest start");
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      assert.equal(fs.existsSync(path.join(sqPath, "src", "keep.txt")), true, "requested sparse path is materialized");
      assert.equal(fs.existsSync(path.join(sqPath, "docs", "skip.txt")), false, "unrelated tracked directory remains out of cone");

      const list = await runSd(["sidequest", "list"], seeded.repoDir, seeded.env);
      assertOk(list, "sidequest list");
      const entries = (JSON.parse(list.stdout) as { data: Array<{ name?: string; state?: string }> }).data;
      const entry = entries.find((candidate) => candidate.name === "sparse-demo");
      assert.ok(entry, "sparse sidequest is listed");
      assert.equal(entry!.state, "active", "sparse sidequest is listed as active");
    } finally {
      fs.rmSync(seeded.root, { recursive: true, force: true });
      fs.rmSync(seeded.home, { recursive: true, force: true });
    }

    const invalidSeeded = await seedSparseRepo("soda-sq-sparse-invalid-");
    try {
      const invalid = await runSd(
        ["sidequest", "start", "invalid-sparse-demo", "--root", invalidSeeded.sqRoot, "--sparse", "missing"],
        invalidSeeded.repoDir,
        invalidSeeded.env,
      );
      assert.notEqual(invalid.status, 0, "invalid sparse sidequest start should fail");
      assert.match(invalid.stderr || invalid.stdout, /sparse path/i, "invalid sparse path should be rejected before sidequest creation");

      const list = await runSd(["sidequest", "list"], invalidSeeded.repoDir, invalidSeeded.env);
      assertOk(list, "sidequest list");
      const entries = (JSON.parse(list.stdout) as { data: Array<{ name?: string; state?: string }> }).data;
      assert.equal(entries.some((candidate) => candidate.name === "invalid-sparse-demo"), false, "invalid sparse sidequest is not listed");
      assert.equal(fs.existsSync(path.join(invalidSeeded.sqRoot, "invalid-sparse-demo")), false, "invalid sparse sidequest directory is not created");
    } finally {
      fs.rmSync(invalidSeeded.root, { recursive: true, force: true });
      fs.rmSync(invalidSeeded.home, { recursive: true, force: true });
    }
  });

  it("reports clean sparse status without phantom deletions for out-of-cone tracked files", async () => {
    const seeded = await seedSparseRepo("soda-sq-sparse-status-");
    try {
      const start = await runSd(["sidequest", "start", "sparse-status", "--root", seeded.sqRoot, "--sparse", "src"], seeded.repoDir, seeded.env);
      assertOk(start, "sparse sidequest start");
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      assert.equal(fs.existsSync(path.join(sqPath, "src", "keep.txt")), true, "requested sparse path is materialized");
      assert.equal(fs.existsSync(path.join(sqPath, "docs", "skip.txt")), false, "unrelated tracked directory remains out of cone");

      const status = await runSd(["status"], sqPath, seeded.env);
      assertOk(status, "sd status");
      const parsed = JSON.parse(status.stdout) as {
        data: {
          summary: {
            clean?: boolean;
            deleted?: number;
            conflicts?: number;
          };
          files?: Array<{ path?: string }>;
        };
      };

      assert.equal(parsed.data.summary.clean, true, `expected clean sparse status but got: ${status.stdout}`);
      assert.equal(parsed.data.summary.deleted, 0, `expected no deletions but got: ${status.stdout}`);
      assert.equal(parsed.data.summary.conflicts, 0, `expected no conflicts but got: ${status.stdout}`);
      assert.ok(
        !((parsed.data.files ?? []).some((entry) => entry.path === "docs/skip.txt")),
        `expected no file entry for out-of-cone tracked file but got: ${status.stdout}`,
      );
    } finally {
      fs.rmSync(seeded.root, { recursive: true, force: true });
      fs.rmSync(seeded.home, { recursive: true, force: true });
    }
  });

  it("submits a sparse sidequest in-cone edit without reporting out-of-cone tracked files as pending deletes", async () => {
    const seeded = await seedSparseRepo("soda-sq-sparse-lifecycle-");
    try {
      const start = await runSd(["sidequest", "start", "sparse-lifecycle", "--root", seeded.sqRoot, "--sparse", "src"], seeded.repoDir, seeded.env);
      assertOk(start, "sparse sidequest start");
      const sqPath = (JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      assert.equal(fs.existsSync(path.join(sqPath, "src", "keep.txt")), true, "requested sparse path is materialized");
      assert.equal(fs.existsSync(path.join(sqPath, "docs", "skip.txt")), false, "unrelated tracked directory remains out of cone");

      fs.writeFileSync(path.join(sqPath, "src", "keep.txt"), "keep from sparse sidequest\n", "utf8");

      const submit = await runSd(["submit", "-d", "sparse edit"], sqPath, seeded.env);
      assertOk(submit, "sd submit");

      const committedFiles = await runRealGit(["show", "--name-only", "--format=", "HEAD"], sqPath, seeded.env);
      assertOk(committedFiles, "git show committed files");
      assert.deepEqual(
        committedFiles.stdout.trim().split(/\r?\n/),
        ["src/keep.txt"],
        "submitted commit should contain exactly the in-cone edit",
      );

      const status = await runSd(["status"], sqPath, seeded.env);
      assertOk(status, "sd status");
      const parsed = JSON.parse(status.stdout) as {
        data: {
          summary?: {
            clean?: boolean;
            deleted?: number;
            conflicts?: number;
          };
        };
      };

      assert.equal(parsed.data.summary?.clean, true, `expected clean status after submit but got: ${status.stdout}`);
      assert.equal(parsed.data.summary?.deleted, 0, `expected no pending deletions but got: ${status.stdout}`);
      assert.equal(parsed.data.summary?.conflicts, 0, `expected no conflicts but got: ${status.stdout}`);
    } finally {
      fs.rmSync(seeded.root, { recursive: true, force: true });
      fs.rmSync(seeded.home, { recursive: true, force: true });
    }
  });
});
