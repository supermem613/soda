import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import { runGitRaw } from "../../src/platform/proc.js";
import { initializeOrAdopt } from "../../src/workspace/initialize.js";
import { repoWorkspaceDir } from "../../src/workspace/paths.js";
import { resetLocalConfigCache } from "../../src/git/configCache.js";
import os from "node:os";
import path from "node:path";

function runGit(cwd: string, args: string[]): void {
  const result = runGitRaw(args, { cwd });
  assert.equal(result.status, 0, result.stderr);
}

function makeRepo(): string {
  const repoRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-init-")));
  runGit(repoRoot, ["init"]);
  runGit(repoRoot, ["config", "--local", "user.name", "tester"]);
  runGit(repoRoot, ["config", "--local", "user.email", "tester@example.invalid"]);
  fs.writeFileSync(path.join(repoRoot, "README.md"), "hello\n");
  runGit(repoRoot, ["add", "."]);
  runGit(repoRoot, ["commit", "-qm", "seed"]);
  return repoRoot;
}

describe("initializeOrAdopt", () => {
  it("creates a complete workspace on a git-only repo", async () => {
    const repoRoot = makeRepo();
    try {
      const meta = await initializeOrAdopt(repoRoot);
      const workspaceDir = repoWorkspaceDir(repoRoot);

      assert.equal(typeof meta.repoId, "string");
      assert.ok(meta.repoId.length > 0);

      const repoIdPath = path.join(workspaceDir, "repo-id");
      assert.equal(fs.existsSync(repoIdPath), true);
      const repoIdContent = fs.readFileSync(repoIdPath, "utf8");
      assert.ok(repoIdContent.trim().length > 0);

      assert.equal(fs.existsSync(path.join(workspaceDir, "meta.json")), true);
    } finally {
      fs.rmSync(repoRoot, { recursive: true, force: true });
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
      fs.rmSync(repoRoot, { recursive: true, force: true });
    }
  });

  it("refreshes originUrl when a remote is connected after the first adopt", async () => {
    const repoRoot = makeRepo();
    try {
      const first = await initializeOrAdopt(repoRoot);
      assert.equal(first.originUrl, null);

      const remoteUrl = "https://example.invalid/team/project.git";
      runGit(repoRoot, ["remote", "add", "origin", remoteUrl]);

      // sd connect runs as a fresh process from sd init, so the origin url it
      // reads is not served from the earlier process's config snapshot.
      resetLocalConfigCache();

      const second = await initializeOrAdopt(repoRoot);
      assert.equal(second.originUrl, remoteUrl);

      const metaPath = path.join(repoWorkspaceDir(repoRoot), "meta.json");
      const persisted = JSON.parse(fs.readFileSync(metaPath, "utf8"));
      assert.equal(persisted.originUrl, remoteUrl);
    } finally {
      fs.rmSync(repoRoot, { recursive: true, force: true });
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
      fs.rmSync(repoRoot, { recursive: true, force: true });
    }
  });
});
