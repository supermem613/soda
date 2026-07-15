import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { installGitInterlock, uninstallGitInterlock } from "../../../src/git/interlock.js";
import { initializeOrAdopt } from "../../../src/workspace/initialize.js";
import { type GitCardDefinition, type GitCardRunContext } from "./harness.js";

function configureUser(ctx: GitCardRunContext): void {
  const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
  assert.equal(userName.status, 0, "user.name should be configured");
  const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
  assert.equal(userEmail.status, 0, "user.email should be configured");
}

export function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

let preCommitBlockedInitialHead = "";

export const preCommitHookCard: GitCardDefinition = {
  name: "pre-commit-hook",
  setup: async (ctx) => {
    configureUser(ctx);
    ctx.writeFile("hello.txt", "hello\n");
    assert.equal(ctx.runCommand(["add", "hello.txt"]).status, 0, "the initial file should be staged");
    assert.equal(ctx.runCommand(["commit", "-m", "initial"]).status, 0, "the initial commit should succeed");
    const initialHead = ctx.runCommand(["rev-parse", "HEAD"]);
    assert.equal(initialHead.status, 0, "HEAD should resolve after the initial commit");
    preCommitBlockedInitialHead = initialHead.stdout.trim();

    ctx.writeFile(".git/hooks/pre-commit", "#!/bin/sh\nexit 1\n");
    fs.chmodSync(path.join(ctx.repoRoot, ".git", "hooks", "pre-commit"), 0o755);
    ctx.writeFile("hello.txt", "hello again\n");
  },
  commands: [
    { args: ["add", "hello.txt"], expectStatus: 0 },
    { args: ["commit", "-m", "blocked"], expectStatus: 1, user: true },
  ],
  sideEffects: [
    {
      name: "failed hook does not advance HEAD",
      assert: (ctx) => {
        const head = ctx.runCommand(["rev-parse", "HEAD"]);
        assert.equal(head.status, 0, "HEAD should still resolve after the blocked commit");
        assert.equal(head.stdout.trim(), preCommitBlockedInitialHead, "the failed commit should not advance HEAD");
      },
    },
    {
      name: "failed hook leaves staged work pending",
      assert: (ctx) => {
        const status = ctx.runCommand(["status", "--short"]);
        assert.equal(status.status, 0, "status should run after the blocked commit");
        assert.ok(status.stdout.includes("hello.txt"), "the blocked commit should leave the modified file pending");
      },
    },
  ],
};

export const rawUserGitCommitBlockedCard: GitCardDefinition = {
  name: "raw-user-git-commit-is-blocked-after-sd-init",
  setup: async (ctx) => {
    ctx.writeFile("README.md", "base\n");
    configureUser(ctx);
    assert.equal(ctx.runCommand(["add", "README.md"]).status, 0, "the initial file should be staged");
    assert.equal(ctx.runCommand(["commit", "-m", "initial"]).status, 0, "the initial commit should succeed");
    await initializeOrAdopt(ctx.repoRoot);
    ctx.writeFile("tracked.txt", "changed\n");
    assert.equal(ctx.runCommand(["add", "tracked.txt"]).status, 0, "the blocked change should be staged");
  },
  commands: [{ args: ["commit", "-m", "raw commit"], expectStatus: 1, user: true }],
  sideEffects: [],
};

export const rawUserGitCommitUnblockedAfterUninitCard: GitCardDefinition = {
  name: "raw-user-git-commit-is-unblocked-after-uninit",
  setup: async (ctx) => {
    ctx.writeFile("README.md", "base\n");
    configureUser(ctx);
    assert.equal(ctx.runCommand(["add", "README.md"]).status, 0, "the initial file should be staged");
    assert.equal(ctx.runCommand(["commit", "-m", "initial"]).status, 0, "the initial commit should succeed");
    await initializeOrAdopt(ctx.repoRoot);
    ctx.writeFile("tracked.txt", "changed\n");
    assert.equal(ctx.runCommand(["add", "tracked.txt"]).status, 0, "the blocked change should be staged");
    const blocked = ctx.runUserCommand(["commit", "-m", "raw commit"]);
    assert.equal(blocked.status, 1, "the initial raw git commit should be blocked before uninit");
    uninstallGitInterlock(ctx.repoRoot);
  },
  commands: [{ args: ["commit", "-m", "raw commit after uninit"], expectStatus: 0, user: true }],
  sideEffects: [],
};

export const rawUserGitPushBlockedCard: GitCardDefinition = {
  name: "raw-user-git-push-is-blocked-after-sd-init",
  setup: async (ctx) => {
    ctx.writeFile("README.md", "base\n");
    configureUser(ctx);
    assert.equal(ctx.runCommand(["add", "README.md"]).status, 0, "the initial file should be staged");
    assert.equal(ctx.runCommand(["commit", "-m", "initial"]).status, 0, "the initial commit should succeed");
    assert.equal(ctx.runCommand(["branch", "-M", "main"]).status, 0, "the initial branch should be renamed to main");
    const remoteDir = path.join(path.dirname(ctx.repoRoot), `${path.basename(ctx.repoRoot)}-remote.git`);
    assert.equal(ctx.runCommand(["init", "--bare", remoteDir]).status, 0, "the remote should be initialized");
    assert.equal(ctx.runCommand(["remote", "add", "origin", remoteDir]).status, 0, "the remote should be configured");
    await initializeOrAdopt(ctx.repoRoot);
  },
  commands: [{ args: ["push", "origin", "main"], expectStatus: 1, user: true }],
  sideEffects: [],
};

export const userGitHookPathCard: GitCardDefinition = {
  name: "user-git-hook-path-is-honored",
  setup: async (ctx) => {
    ctx.writeFile("hello.txt", "hello\n");
    assert.equal(ctx.runUserCommand(["config", "--local", "user.name", "Contract Card"]).status, 0, "user.name should be configured");
    assert.equal(ctx.runUserCommand(["config", "--local", "user.email", "contract@example.com"]).status, 0, "user.email should be configured");
    assert.equal(ctx.runUserCommand(["add", "hello.txt"]).status, 0, "the initial file should be staged");
    assert.equal(ctx.runUserCommand(["commit", "-m", "initial"]).status, 0, "the initial commit should succeed");

    const hooksDir = path.join(ctx.repoRoot, "custom-hooks");
    fs.mkdirSync(hooksDir, { recursive: true });
    const hookPath = path.join(hooksDir, "pre-commit");
    fs.writeFileSync(hookPath, "#!/bin/sh\nexit 1\n", "utf8");
    fs.chmodSync(hookPath, 0o755);

    assert.equal(
      ctx.runUserCommand(["config", "core.hooksPath", hooksDir]).status,
      0,
      "core.hooksPath should be configured for the user git commit",
    );
    ctx.writeFile("hello.txt", "hello again\n");
  },
  commands: [
    { args: ["commit", "-m", "blocked"], expectStatus: 1, user: true },
    { args: ["commit", "--allow-empty", "-m", "trusted"], expectStatus: 0 },
  ],
  sideEffects: [
    {
      name: "user git honors a configured core.hooksPath",
      assert: (ctx) => {
        const configured = ctx.runUserCommand(["config", "--get", "core.hooksPath"]);
        assert.equal(configured.status, 0, "core.hooksPath should still be configured");
        assert.equal(
          path.normalize(configured.stdout.trim()),
          path.normalize(path.join(ctx.repoRoot, "custom-hooks")),
          "the configured hooks path should be preserved",
        );
      },
    },
  ],
};

export const coexistencePriorHookCard: GitCardDefinition = {
  name: "coexistence-prior-hook-is-preserved",
  setup: async (ctx) => {
    ctx.writeFile("README.md", "base\n");
    configureUser(ctx);
    assert.equal(ctx.runCommand(["add", "README.md"]).status, 0, "the initial file should be staged");
    assert.equal(ctx.runCommand(["commit", "-m", "initial"]).status, 0, "the initial commit should succeed");

    const hooksDir = path.join(ctx.repoRoot, "custom-hooks");
    fs.mkdirSync(hooksDir, { recursive: true });
    const hookPath = path.join(hooksDir, "pre-commit");
    fs.writeFileSync(
      hookPath,
      "#!/bin/sh\nrepo_root=$(git rev-parse --show-toplevel)\nprintf 'ran\\n' >> \"$repo_root/.hook-marker\"\nexit 0\n",
      "utf8",
    );
    fs.chmodSync(hookPath, 0o755);

    assert.equal(
      ctx.runUserCommand(["config", "core.hooksPath", hooksDir]).status,
      0,
      "a custom hooks path should be configured for the coexistence repo",
    );
    installGitInterlock(ctx.repoRoot, { adoptPriorHooks: true });

    ctx.writeFile("tracked.txt", "changed\n");
    assert.equal(ctx.runCommand(["add", "tracked.txt"]).status, 0, "the change to be committed should be staged");
  },
  commands: [
    { args: ["commit", "-m", "raw commit"], expectStatus: 1, user: true },
    { args: ["commit", "-m", "trusted commit"], expectStatus: 0 },
  ],
  sideEffects: [
    {
      name: "trusted git commits delegate to the captured prior hook",
      assert: (ctx) => {
        const markerPath = path.join(ctx.repoRoot, ".hook-marker");
        assert.equal(fs.existsSync(markerPath), true, "the trusted commit should run the captured prior hook");
        assert.equal(fs.readFileSync(markerPath, "utf8"), "ran\n", "the prior hook should run only for the trusted commit");
      },
    },
  ],
};
