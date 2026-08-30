import path from "node:path";

import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { installGitInterlock } from "../../src/git/interlock.js";
import { readInterlockMeta } from "../../src/git/interlockMeta.js";
import { fs } from "../../src/platform/hostFs.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

function getLocalConfigValue(repo: TestRepo, key: string): string {
  const out = repo.runGit(["config", "--get", key]);
  assert.equal(out.status, 0, out.stderr || out.stdout);
  return out.stdout.trim();
}

function installWithAdoption(repo: TestRepo) {
  const install = /* SAFETY: asserted as ( repoRoot: string, options?: { adoptPriorHooks?: boolean }, ) => { configuredHooksPath: string | null }. */ installGitInterlock as (
    repoRoot: string,
    options?: { adoptPriorHooks?: boolean },
  ) => { configuredHooksPath: string | null };
  return install(repo.cwd, { adoptPriorHooks: true });
}

describe("git interlock install adoption", () => {
  it("captures a pre-existing hooks path verbatim when adoption is opted in", () => {
    const repo = new TestRepo();
    try {
      const priorHooksPath = ".user-hooks";
      repo.runGit(["config", "--local", "core.hooksPath", priorHooksPath]);

      const inspection = installWithAdoption(repo);
      const managedHooksDir = path.join(repoWorkspaceDir(repo.cwd), "git-hooks").replace(/\\/g, "/");
      const recordedMeta = readInterlockMeta(repoWorkspaceDir(repo.cwd));

      assert.equal(inspection.configuredHooksPath, managedHooksDir);
      assert.ok(recordedMeta, "adoption should write git interlock metadata");
      assert.equal(recordedMeta?.priorHooksPath, priorHooksPath, "adoption should record the prior path verbatim");
      assert.equal(getLocalConfigValue(repo, "core.hooksPath"), managedHooksDir);
      const priorPathPointer = fs.readFileSync(path.join(repoWorkspaceDir(repo.cwd), "git-hooks", "prior.path"), "utf8").trim();
      assert.equal(priorPathPointer, path.resolve(repo.cwd, priorHooksPath).replace(/\\/g, "/"));
    } finally {
      repo.destroy();
    }
  });

  it("adopts a pre-existing hooks path by default without an integrate flag", () => {
    const repo = new TestRepo();
    try {
      const priorHooksPath = ".user-hooks";
      repo.runGit(["config", "--local", "core.hooksPath", priorHooksPath]);

      const inspection = installGitInterlock(repo.cwd);
      const managedHooksDir = path.join(repoWorkspaceDir(repo.cwd), "git-hooks").replace(/\\/g, "/");
      const recordedMeta = readInterlockMeta(repoWorkspaceDir(repo.cwd));

      assert.equal(inspection.configuredHooksPath, managedHooksDir);
      assert.ok(recordedMeta, "default install should write git interlock metadata");
      assert.equal(recordedMeta?.priorHooksPath, priorHooksPath, "default install should record the prior path verbatim");
      assert.equal(getLocalConfigValue(repo, "core.hooksPath"), managedHooksDir);
      const priorPathPointer = fs.readFileSync(path.join(repoWorkspaceDir(repo.cwd), "git-hooks", "prior.path"), "utf8").trim();
      assert.equal(priorPathPointer, path.resolve(repo.cwd, priorHooksPath).replace(/\\/g, "/"));
    } finally {
      repo.destroy();
    }
  });
});
