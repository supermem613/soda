import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import { initializeOrAdopt } from "../../src/workspace/initialize.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { resetLocalConfigCache } from "../../src/git/configCache.js";
import os from "node:os";
import path from "node:path";
import { materializePlainSeed } from "../contracts/git/plain-seed.js";
import { removeTempDir } from "../support/temp.js";
import { runtimeTypeName } from "../../src/domain/runtime-type.js";

/** Zero-git SETUP: checked-in plain tip (README + hello on main). */
function makeRepo(): string {
  const repoRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-init-")));
  materializePlainSeed(repoRoot);
  return repoRoot;
}

describe("initializeOrAdopt", () => {
  it("creates a complete workspace on a git-only repo", async () => {
    const repoRoot = makeRepo();
    try {
      const meta = await initializeOrAdopt(repoRoot);
      const workspaceDir = repoWorkspaceDir(repoRoot);

      assert.equal(runtimeTypeName(meta.repoId), "string");
      assert.ok(meta.repoId.length > 0);

      const repoIdPath = path.join(workspaceDir, "repo-id");
      assert.equal(fs.existsSync(repoIdPath), true);
      const repoIdContent = fs.readFileSync(repoIdPath, "utf8");
      assert.ok(repoIdContent.trim().length > 0);

      assert.equal(fs.existsSync(path.join(workspaceDir, "meta.json")), true);
    } finally {
      removeTempDir(repoRoot);
    }
  });

  it("is idempotent: a second call returns the same identity and does not rewrite state", async () => {
    const repoRoot = makeRepo();
    try {
      const first = await initializeOrAdopt(repoRoot);
      const workspaceDir = repoWorkspaceDir(repoRoot);
      const repoIdPath = path.join(workspaceDir, "repo-id");
      const metaPath = path.join(workspaceDir, "meta.json");

      const firstRepoId = fs.readFileSync(repoIdPath, "utf8");
      const firstMeta = fs.readFileSync(metaPath, "utf8");

      const second = await initializeOrAdopt(repoRoot);

      const secondRepoId = fs.readFileSync(repoIdPath, "utf8");
      const secondMeta = fs.readFileSync(metaPath, "utf8");

      assert.equal(secondRepoId, firstRepoId);
      assert.equal(secondMeta, firstMeta);
      assert.equal(first.repoId, second.repoId);
    } finally {
      removeTempDir(repoRoot);
    }
  });

  it("refreshes originUrl when a remote is connected after the first adopt", async () => {
    const repoRoot = makeRepo();
    try {
      const first = await initializeOrAdopt(repoRoot);
      assert.equal(first.originUrl, null);

      const remoteUrl = "https://example.invalid/team/project.git";
      // FS plant origin — no `git remote add` SETUP spawn.
      fs.appendFileSync(
        path.join(repoRoot, ".git", "config"),
        `\n[remote "origin"]\n\turl = ${remoteUrl}\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n`,
      );

      // sd connect runs as a fresh process from sd init, so the origin url it
      // reads is not served from the earlier process's config snapshot.
      resetLocalConfigCache();

      const second = await initializeOrAdopt(repoRoot);
      assert.equal(second.originUrl, remoteUrl);

      const metaPath = path.join(repoWorkspaceDir(repoRoot), "meta.json");
      const persisted = JSON.parse(fs.readFileSync(metaPath, "utf8"));
      assert.equal(persisted.originUrl, remoteUrl);
    } finally {
      removeTempDir(repoRoot);
    }
  });

  it("serializes concurrent initialization into one consistent workspace", async () => {
    const repoRoot = makeRepo();
    try {
      const [a, b] = await Promise.all([initializeOrAdopt(repoRoot), initializeOrAdopt(repoRoot)]);

      assert.equal(a.repoId, b.repoId);

      const repoIdPath = path.join(repoWorkspaceDir(repoRoot), "repo-id");
      assert.equal(fs.existsSync(repoIdPath), true);
      const repoIdContent = fs.readFileSync(repoIdPath, "utf8");
      assert.ok(repoIdContent.trim().length > 0);
    } finally {
      removeTempDir(repoRoot);
    }
  });
});
