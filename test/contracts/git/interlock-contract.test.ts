import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { uninstallGitInterlock } from "../../../src/git/interlock.js";
import { initializeOrAdopt } from "../../../src/workspace/initialize.js";
import { runGitCard, type GitCardDefinition, type GitCardRunContext } from "./harness.js";

function configureUser(ctx: GitCardRunContext): void {
  const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
  assert.equal(userName.status, 0, "user.name should be configured");
  const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
  assert.equal(userEmail.status, 0, "user.email should be configured");
}

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

let preCommitBlockedInitialHead = "";

const preCommitHookCard: GitCardDefinition = {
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

const rawUserGitCommitBlockedCard: GitCardDefinition = {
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

const rawUserGitCommitUnblockedAfterUninitCard: GitCardDefinition = {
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

const rawUserGitPushBlockedCard: GitCardDefinition = {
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

const userGitHookPathCard: GitCardDefinition = {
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

describe("git interlock contracts", () => {
  it("runs a pre-commit hook card", async () => {
    const result = await runGitCard(preCommitHookCard);
    assert.equal(result.commands.length, 2, "the hook card should stage and attempt the blocked commit");
    assert.equal(result.commands[0].status, 0, "the hook card should stage the modified file");
    assert.equal(result.commands[1].status, 1, "the hook card should observe the blocked commit");
  });

  it("runs a raw user git commit card against the runner-selected production backend", async () => {
    const result = await runGitCard(rawUserGitCommitBlockedCard);
    assert.equal(result.commands.length, 1, "the raw-user-git-commit card should run the blocked commit command");
    const [commitCommand] = result.commands;
    assert.equal(commitCommand.status, 1, "the blocked commit should fail");
    const output = combineOutput(commitCommand);
    assert.match(output, /raw git commit blocked/i, "the blocked commit should mention the raw commit interlock");
    assert.match(output, /sd submit/i, "the blocked commit should point users to sd submit");
  });

  it("runs a raw user git commit after uninit card against the runner-selected production backend", async () => {
    const result = await runGitCard(rawUserGitCommitUnblockedAfterUninitCard);
    assert.equal(result.commands.length, 1, "the raw-user-git-after-uninit card should run the unblocked commit command");
    assert.equal(result.commands[0].status, 0, "the raw commit after uninit should succeed");
  });

  it("runs a raw user git push card against the runner-selected production backend", async () => {
    const result = await runGitCard(rawUserGitPushBlockedCard);
    assert.equal(result.commands.length, 1, "the raw-user-git-push card should run the blocked push command");
    const [pushCommand] = result.commands;
    assert.equal(pushCommand.status, 1, "the blocked push should fail");
    const output = combineOutput(pushCommand);
    assert.match(output, /raw git push blocked/i, "the blocked push should mention the raw push interlock");
    assert.match(output, /sd push/i, "the blocked push should point users to sd push");
  });

  it("runs a user-git hook-path card against the runner-selected production backend", async () => {
    const result = await runGitCard(userGitHookPathCard);
    assert.equal(result.commands.length, 2, "the hook-path card should run the blocked and trusted commit commands");
    assert.equal(result.commands[0].status, 1, "the hook-path card should observe the blocked user git commit");
    assert.equal(result.commands[1].status, 0, "the hook-path card should allow the trusted commit to proceed");
  });
});
