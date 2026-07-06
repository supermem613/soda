import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { makeEnv, mkTempDir, runGit, runSd } from "../../interop/support/real-interop.js";

interface DoctorRecord {
  name?: string;
  ok?: boolean;
  issueKind?: string;
}

interface DoctorPayload {
  ok: boolean;
  command: string;
  schemaVersion: number;
  timingMs: number;
  data: DoctorRecord[];
}

function parseDoctor(stdout: string): DoctorPayload {
  return JSON.parse(stdout) as DoctorPayload;
}

function assertEnvelope(payload: DoctorPayload): void {
  assert.equal(payload.ok, true);
  assert.equal(payload.command, "doctor");
  assert.equal(payload.schemaVersion, 2);
  assert.ok(Array.isArray(payload.data));
  assert.equal(typeof payload.timingMs, "number");
}

async function initGitRepo(env: NodeJS.ProcessEnv): Promise<{ repoDir: string; cleanup: () => void }> {
  const root = mkTempDir("soda-doctor-prod-");
  const repoDir = path.join(root, "repo");
  fs.mkdirSync(repoDir, { recursive: true });
  assert.equal((await runGit(["init", "-b", "main"], repoDir, env)).status, 0, "git init");
  assert.equal((await runGit(["config", "user.name", "Test User"], repoDir, env)).status, 0);
  assert.equal((await runGit(["config", "user.email", "test@example.com"], repoDir, env)).status, 0);
  return {
    repoDir,
    cleanup: () => {
      fs.rmSync(root, { recursive: true, force: true });
    },
  };
}

async function configuredHooksPath(repoDir: string, env: NodeJS.ProcessEnv): Promise<string> {
  const res = await runGit(["config", "--get", "core.hooksPath"], repoDir, env);
  return res.stdout.trim();
}

describe("sd doctor production interop", () => {
  it("adopts a git-only repo: doctor flags the missing interlock and a single --fix reaches healthy", async () => {
    const home = mkTempDir("soda-doctor-env-");
    const env = makeEnv(home);
    const { repoDir, cleanup } = await initGitRepo(env);

    try {
      // A plain `git init` repo was never adopted by soda, so it legitimately
      // has no managed interlock. Doctor must report that and exit non-zero.
      const before = await runSd(["doctor"], repoDir, env);
      assert.notEqual(before.status, 0, "doctor should flag the missing interlock on a git-only repo");
      const beforePayload = parseDoctor(before.stdout);
      assertEnvelope(beforePayload);
      const issue = beforePayload.data.find((r) => r.name === "git-interlock");
      assert.ok(issue, "expected a git-interlock record");
      assert.equal(issue?.ok, false);
      assert.equal(issue?.issueKind, "missing-core-hooks-path");

      // A single `--fix` adopts the repo: it installs the interlock and mints
      // the repo identity that the new `.sd` workspace requires, so the run
      // itself converges to healthy without a second pass.
      const fixed = await runSd(["doctor", "--fix"], repoDir, env);
      assert.equal(fixed.status, 0, `single --fix should reach healthy: ${fixed.stdout}`);

      // Re-running doctor confirms the adopted repo is healthy and that the
      // managed interlock is now wired into core.hooksPath.
      const after = await runSd(["doctor"], repoDir, env);
      assert.equal(after.status, 0, `doctor should be healthy after --fix: ${after.stdout}`);
      assertEnvelope(parseDoctor(after.stdout));

      const hooksPath = await configuredHooksPath(repoDir, env);
      assert.ok(hooksPath.length > 0, "core.hooksPath should be configured after --fix");
      assert.ok(hooksPath.includes(".sd"), `core.hooksPath should point into .sd: ${hooksPath}`);
    } finally {
      cleanup();
      fs.rmSync(home, { recursive: true, force: true });
    }
  });

  it("reports a healthy doctor result on an sd-bootstrapped repo", async () => {
    const home = mkTempDir("soda-doctor-env-");
    const env = makeEnv(home);
    const { repoDir, cleanup } = await initGitRepo(env);

    try {
      // Establishing the workspace installs the interlock and mints the repo
      // identity. `sd init` is the single mechanism that creates `.sd`; sd status
      // no longer bootstraps as a side effect.
      const init = await runSd(["init"], repoDir, env);
      assert.equal(init.status, 0, `sd init should establish the workspace: ${init.stdout}`);

      const result = await runSd(["doctor"], repoDir, env);
      assert.equal(result.status, 0, `sd doctor should be healthy on a bootstrapped repo: ${result.stdout}`);
      assertEnvelope(parseDoctor(result.stdout));

      const hooksPath = await configuredHooksPath(repoDir, env);
      assert.ok(hooksPath.includes(".sd"), `core.hooksPath should point into .sd: ${hooksPath}`);
    } finally {
      cleanup();
      fs.rmSync(home, { recursive: true, force: true });
    }
  });
});
