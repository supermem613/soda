import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { installGitInterlock, uninstallGitInterlock } from "../../../src/git/interlock.js";
import { initializeOrAdopt } from "../../../src/workspace/initialize.js";
import { type GitManifestHandlersFactory } from "./harness.js";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "../dsl/manifest.js";

const interlockManifest = validateContractManifest(
  JSON.parse(
    fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/dsl/manifests/m06-interlock-a.manifest.json"),
      "utf8",
    ),
  ) as ContractManifest,
);
const pushManifest = validateContractManifest(
  JSON.parse(
    fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/dsl/manifests/m07-interlock-b.manifest.json"),
      "utf8",
    ),
  ),
) as ContractManifest;
const rawUserGitPushContractCandidate = pushManifest.contracts.find(
  (contract) => contract.id === "interlock-push",
);
if (!rawUserGitPushContractCandidate) {
  throw new Error("manifest contract interlock-push is required");
}
const rawUserGitPushContract: ContractManifestContract = rawUserGitPushContractCandidate;
export { rawUserGitPushContract };

const coexistencePriorHookContractCandidate = interlockManifest.contracts.find(
  (contract) => contract.id === "interlock-coexistence-prior-hook",
);
if (!coexistencePriorHookContractCandidate) {
  throw new Error("manifest contract interlock-coexistence-prior-hook is required");
}
const coexistencePriorHookContract: ContractManifestContract = coexistencePriorHookContractCandidate;
export { coexistencePriorHookContract };

const userGitHookPathContractCandidate = interlockManifest.contracts.find(
  (contract) => contract.id === "interlock-hook-path",
);
if (!userGitHookPathContractCandidate) {
  throw new Error("manifest contract interlock-hook-path is required");
}
const userGitHookPathContract: ContractManifestContract = userGitHookPathContractCandidate;
export { userGitHookPathContract };

const preCommitHookContractCandidate = interlockManifest.contracts.find(
  (contract) => contract.id === "interlock-pre-commit",
);
if (!preCommitHookContractCandidate) {
  throw new Error("manifest contract interlock-pre-commit is required");
}
const preCommitHookContract: ContractManifestContract = preCommitHookContractCandidate;
export { preCommitHookContract };

export function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

let preCommitBlockedInitialHead = "";

export const preCommitHookHandlers: GitManifestHandlersFactory = (ctx, commands) => ({
  "pre-commit-harness-init": () => {
    const init = ctx.runCommand(["init"]);
    assert.equal(init.status, 0, "git init should succeed for contract cards");
  },
  "pre-commit-config-user-name": () => {
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
  },
  "pre-commit-config-user-email": () => {
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  "pre-commit-write-initial-file": () => {
    ctx.writeFile("hello.txt", "hello\n");
  },
  "pre-commit-stage-initial-file": () => {
    const staged = ctx.runCommand(["add", "hello.txt"]);
    assert.equal(staged.status, 0, "the initial file should be staged");
  },
  "pre-commit-create-initial-commit": () => {
    const initial = ctx.runCommand(["commit", "-m", "initial"]);
    assert.equal(initial.status, 0, "the initial commit should succeed");
  },
  "pre-commit-capture-initial-head": () => {
    const initialHead = ctx.runCommand(["rev-parse", "HEAD"]);
    assert.equal(initialHead.status, 0, "HEAD should resolve after the initial commit");
    preCommitBlockedInitialHead = initialHead.stdout.trim();
  },
  "pre-commit-write-blocking-hook": () => {
    ctx.writeFile(".git/hooks/pre-commit", "#!/bin/sh\nexit 1\n");
  },
  "pre-commit-enable-blocking-hook": () => {
    fs.chmodSync(path.join(ctx.repoRoot, ".git", "hooks", "pre-commit"), 0o755);
  },
  "pre-commit-write-modified-file": () => {
    ctx.writeFile("hello.txt", "hello again\n");
  },
  "pre-commit-product-stage-modified-file": () => {
    const staged = ctx.runCommand(["add", "hello.txt"]);
    commands.push(staged);
    assert.equal(staged.status, 0, "pre-commit-hook command add hello.txt should exit 0");
  },
  "pre-commit-blocked-user-commit": () => {
    const blocked = ctx.runUserCommand(["commit", "-m", "blocked"]);
    commands.push(blocked);
    assert.equal(blocked.status, 1, "pre-commit-hook command commit -m blocked should exit 1");
  },
  "pre-commit-head-observation": () => {
    const head = ctx.runCommand(["rev-parse", "HEAD"]);
    assert.equal(head.status, 0, "HEAD should still resolve after the blocked commit");
    assert.equal(head.stdout.trim(), preCommitBlockedInitialHead, "the failed commit should not advance HEAD");
  },
  "pre-commit-staged-work-observation": () => {
    const status = ctx.runCommand(["status", "--short"]);
    assert.equal(status.status, 0, "status should run after the blocked commit");
    assert.ok(status.stdout.includes("hello.txt"), "the blocked commit should leave the modified file pending");
  },
  "pre-commit-command-count-observation": () => {
    assert.equal(commands.length, 2, "the hook card should stage and attempt the blocked commit");
  },
  "pre-commit-stage-status-observation": () => {
    assert.equal(commands[0].status, 0, "the hook card should stage the modified file");
  },
  "pre-commit-blocked-status-observation": () => {
    assert.equal(commands[1].status, 1, "the hook card should observe the blocked commit");
  },
});

const uninitContractCandidate = pushManifest.contracts.find(
  (contract) => contract.id === "interlock-uninit",
);
if (!uninitContractCandidate) {
  throw new Error("manifest contract interlock-uninit is required");
}
const uninitContract: ContractManifestContract = uninitContractCandidate;
export { uninitContract };

export const uninitHandlers: GitManifestHandlersFactory = (ctx, commands) => {
  let blockedOutput = "";
  return {
    "uninit-harness-init": () => {
      const init = ctx.runCommand(["init"]);
      assert.equal(init.status, 0, "git init should succeed for contract cards");
    },
    "uninit-write-readme": () => {
      ctx.writeFile("README.md", "base\n");
    },
    "uninit-config-user-name": () => {
      const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
      assert.equal(userName.status, 0, "user.name should be configured");
    },
    "uninit-config-user-email": () => {
      const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
      assert.equal(userEmail.status, 0, "user.email should be configured");
    },
    "uninit-add-readme": () => {
      const staged = ctx.runCommand(["add", "README.md"]);
      assert.equal(staged.status, 0, "the initial file should be staged");
    },
    "uninit-initial-commit": () => {
      const initial = ctx.runCommand(["commit", "-m", "initial"]);
      assert.equal(initial.status, 0, "the initial commit should succeed");
    },
    "uninit-install-interlock": async () => {
      await initializeOrAdopt(ctx.repoRoot);
    },
    "uninit-write-tracked": () => {
      ctx.writeFile("tracked.txt", "changed\n");
    },
    "uninit-add-tracked": () => {
      const staged = ctx.runCommand(["add", "tracked.txt"]);
      assert.equal(staged.status, 0, "the blocked change should be staged");
    },
    "uninit-blocked-raw-commit": () => {
      const blocked = ctx.runUserCommand(["commit", "-m", "raw commit"]);
      commands.push(blocked);
      blockedOutput = combineOutput(blocked);
      assert.equal(blocked.status, 1, "the initial raw git commit should be blocked before uninit");
    },
    "uninit-output-interlock": () => {
      assert.match(blockedOutput, /raw git commit blocked/i, "the blocked commit should mention the raw commit interlock");
    },
    "uninit-output-guidance": () => {
      assert.match(blockedOutput, /sd submit/i, "the blocked commit should point users to sd submit");
    },
    "uninit-remove-interlock": () => {
      uninstallGitInterlock(ctx.repoRoot);
    },
    "uninit-successful-raw-commit": () => {
      const successful = ctx.runUserCommand(["commit", "-m", "raw commit after uninit"]);
      commands.push(successful);
      assert.equal(successful.status, 0, "the raw commit after uninit should succeed");
    },
  };
};

export const coexistencePriorHookHandlers: GitManifestHandlersFactory = (ctx, commands) => ({
  "coexistence-harness-init": () => {
    const init = ctx.runCommand(["init"]);
    assert.equal(init.status, 0, "git init should succeed for contract cards");
  },
  "coexistence-config-user-name": () => {
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
  },
  "coexistence-config-user-email": () => {
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  "coexistence-create-hooks-directory": () => {
    const hooksDir = path.join(ctx.repoRoot, "custom-hooks");
    fs.mkdirSync(hooksDir, { recursive: true });
  },
  "coexistence-write-prior-hook": () => {
    const hookPath = path.join(ctx.repoRoot, "custom-hooks", "pre-commit");
    fs.writeFileSync(
      hookPath,
      "#!/bin/sh\nrepo_root=$(git rev-parse --show-toplevel)\nprintf 'ran\\n' >> \"$repo_root/.hook-marker\"\nexit 0\n",
      "utf8",
    );
  },
  "coexistence-enable-prior-hook": () => {
    const hookPath = path.join(ctx.repoRoot, "custom-hooks", "pre-commit");
    fs.chmodSync(hookPath, 0o755);
  },
  "coexistence-configure-hooks-path": () => {
    const hooksDir = path.join(ctx.repoRoot, "custom-hooks");
    const configured = ctx.runUserCommand(["config", "core.hooksPath", hooksDir]);
    assert.equal(
      configured.status,
      0,
      "a custom hooks path should be configured for the coexistence repo",
    );
  },
  "coexistence-install-interlock": () => {
    installGitInterlock(ctx.repoRoot, { adoptPriorHooks: true });
  },
  "coexistence-raw-user-commit": () => {
    const raw = ctx.runUserCommand(["commit", "--allow-empty", "-m", "raw commit"]);
    commands.push(raw);
    assert.equal(
      raw.status,
      1,
      "coexistence-prior-hook-is-preserved command commit --allow-empty -m raw commit should exit 1",
    );
  },
  "coexistence-trusted-product-commit": () => {
    const trusted = ctx.runCommand(["commit", "--allow-empty", "-m", "trusted commit"]);
    commands.push(trusted);
    assert.equal(
      trusted.status,
      0,
      "coexistence-prior-hook-is-preserved command commit --allow-empty -m trusted commit should exit 0",
    );
  },
  "coexistence-prior-hook-observation": () => {
    const markerPath = path.join(ctx.repoRoot, ".hook-marker");
    assert.equal(fs.existsSync(markerPath), true, "the trusted commit should run the captured prior hook");
    assert.equal(fs.readFileSync(markerPath, "utf8"), "ran\n", "the prior hook should run only for the trusted commit");
  },
  "coexistence-command-count-observation": () => {
    assert.equal(commands.length, 2, "the coexistence card should run the blocked and trusted commit commands");
  },
  "coexistence-blocked-status-observation": () => {
    assert.equal(commands[0].status, 1, "the coexistence card should observe the blocked raw user commit");
  },
  "coexistence-trusted-status-observation": () => {
    assert.equal(commands[1].status, 0, "the coexistence card should allow the trusted commit to proceed");
  },
});

export const userGitHookPathHandlers: GitManifestHandlersFactory = (ctx, commands) => ({
  "hook-path-harness-init": () => {
    const init = ctx.runCommand(["init"]);
    assert.equal(init.status, 0, "git init should succeed for contract cards");
  },
  "hook-path-write-initial-file": () => {
    ctx.writeFile("hello.txt", "hello\n");
  },
  "hook-path-user-config-name": () => {
    const userName = ctx.runUserCommand([
      "config",
      "--local",
      "user.name",
      "Contract Card",
    ]);
    assert.equal(userName.status, 0, "user.name should be configured");
  },
  "hook-path-user-config-email": () => {
    const userEmail = ctx.runUserCommand([
      "config",
      "--local",
      "user.email",
      "contract@example.com",
    ]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  "hook-path-user-stage-initial-file": () => {
    const staged = ctx.runUserCommand(["add", "hello.txt"]);
    assert.equal(staged.status, 0, "the initial file should be staged");
  },
  "hook-path-user-initial-commit": () => {
    const initial = ctx.runUserCommand(["commit", "-m", "initial"]);
    assert.equal(initial.status, 0, "the initial commit should succeed");
  },
  "hook-path-create-hooks-directory": () => {
    const hooksDir = path.join(ctx.repoRoot, "custom-hooks");
    fs.mkdirSync(hooksDir, { recursive: true });
  },
  "hook-path-write-blocking-hook": () => {
    const hookPath = path.join(ctx.repoRoot, "custom-hooks", "pre-commit");
    fs.writeFileSync(hookPath, "#!/bin/sh\nexit 1\n", "utf8");
  },
  "hook-path-enable-blocking-hook": () => {
    const hookPath = path.join(ctx.repoRoot, "custom-hooks", "pre-commit");
    fs.chmodSync(hookPath, 0o755);
  },
  "hook-path-configure-hooks-path": () => {
    const hooksDir = path.join(ctx.repoRoot, "custom-hooks");
    const configured = ctx.runUserCommand(["config", "core.hooksPath", hooksDir]);
    assert.equal(
      configured.status,
      0,
      "core.hooksPath should be configured for the user git commit",
    );
  },
  "hook-path-write-modified-file": () => {
    ctx.writeFile("hello.txt", "hello again\n");
  },
  "hook-path-blocked-user-commit": () => {
    const blocked = ctx.runUserCommand(["commit", "-m", "blocked"]);
    commands.push(blocked);
    assert.equal(
      blocked.status,
      1,
      "user-git-hook-path-is-honored command commit -m blocked should exit 1",
    );
  },
  "hook-path-trusted-product-commit": () => {
    const trusted = ctx.runCommand(["commit", "--allow-empty", "-m", "trusted"]);
    commands.push(trusted);
    assert.equal(
      trusted.status,
      0,
      "user-git-hook-path-is-honored command commit --allow-empty -m trusted should exit 0",
    );
  },
  "hook-path-preservation-observation": () => {
    const configured = ctx.runUserCommand(["config", "--get", "core.hooksPath"]);
    assert.equal(configured.status, 0, "core.hooksPath should still be configured");
    assert.equal(
      path.normalize(configured.stdout.trim()),
      path.normalize(path.join(ctx.repoRoot, "custom-hooks")),
      "the configured hooks path should be preserved",
    );
  },
  "hook-path-command-count-observation": () => {
    assert.equal(
      commands.length,
      2,
      "the hook-path card should run the blocked and trusted commit commands",
    );
  },
  "hook-path-blocked-status-observation": () => {
    assert.equal(
      commands[0].status,
      1,
      "the hook-path card should observe the blocked user git commit",
    );
  },
  "hook-path-trusted-status-observation": () => {
    assert.equal(
      commands[1].status,
      0,
      "the hook-path card should allow the trusted commit to proceed",
    );
  },
});

export const rawUserGitPushHandlers: GitManifestHandlersFactory = (ctx, commands) => ({
  "push-harness-init": () => {
    const init = ctx.runCommand(["init"]);
    assert.equal(init.status, 0, "git init should succeed for contract cards");
  },
  "push-fixture": () => {
    ctx.writeFile("README.md", "base\n");
  },
  "push-config-user-name": () => {
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
  },
  "push-config-user-email": () => {
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  "push-stage-initial-file": () => {
    const staged = ctx.runCommand(["add", "README.md"]);
    assert.equal(staged.status, 0, "the initial file should be staged");
  },
  "push-create-initial-commit": () => {
    const initial = ctx.runCommand(["commit", "-m", "initial"]);
    assert.equal(initial.status, 0, "the initial commit should succeed");
  },
  "push-rename-initial-branch": () => {
    const renamed = ctx.runCommand(["branch", "-M", "main"]);
    assert.equal(renamed.status, 0, "the initial branch should be renamed to main");
  },
  "push-initialize-bare-remote": () => {
    const remoteDir = path.join(path.dirname(ctx.repoRoot), `${path.basename(ctx.repoRoot)}-remote.git`);
    const initialized = ctx.runCommand(["init", "--bare", remoteDir]);
    assert.equal(initialized.status, 0, "the remote should be initialized");
  },
  "push-configure-origin-remote": () => {
    const remoteDir = path.join(path.dirname(ctx.repoRoot), `${path.basename(ctx.repoRoot)}-remote.git`);
    const configured = ctx.runCommand(["remote", "add", "origin", remoteDir]);
    assert.equal(configured.status, 0, "the remote should be configured");
  },
  "push-install-interlock": async () => {
    await initializeOrAdopt(ctx.repoRoot);
  },
  "push-user-git-status": () => {
    const push = ctx.runUserCommand(["push", "origin", "main"]);
    commands.push(push);
    assert.equal(
      push.status,
      1,
      "raw-user-git-push-is-blocked-after-sd-init command push origin main should exit 1",
    );
  },
  "push-output-interlock": () => {
    assert.match(
      combineOutput(commands[0]),
      /raw git push blocked/i,
      "the blocked push should mention the raw push interlock",
    );
  },
  "push-output-guidance": () => {
    assert.match(
      combineOutput(commands[0]),
      /sd push/i,
      "the blocked push should point users to sd push",
    );
  },
});

export const rawUserGitCommitHandlers: GitManifestHandlersFactory = (ctx, commands) => ({
  "raw-commit-harness-init": () => {
    const init = ctx.runCommand(["init"]);
    assert.equal(init.status, 0, "git init should succeed for contract cards");
  },
  "raw-commit-write-readme": () => {
    ctx.writeFile("README.md", "base\n");
  },
  "raw-commit-config-user-name": () => {
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
  },
  "raw-commit-config-user-email": () => {
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  "raw-commit-add-readme": () => {
    const staged = ctx.runCommand(["add", "README.md"]);
    assert.equal(staged.status, 0, "the initial file should be staged");
  },
  "raw-commit-initial-commit": () => {
    const initial = ctx.runCommand(["commit", "-m", "initial"]);
    assert.equal(initial.status, 0, "the initial commit should succeed");
  },
  "raw-commit-install-interlock": async () => {
    await initializeOrAdopt(ctx.repoRoot);
  },
  "raw-commit-write-tracked": () => {
    ctx.writeFile("tracked.txt", "changed\n");
  },
  "raw-commit-add-tracked": () => {
    const staged = ctx.runCommand(["add", "tracked.txt"]);
    assert.equal(staged.status, 0, "the blocked change should be staged");
  },
  "raw-commit-user-git-status": () => {
    const commit = ctx.runUserCommand(["commit", "-m", "raw commit"]);
    commands.push(commit);
    assert.equal(
      commit.status,
      1,
      "raw-user-git-commit-is-blocked-after-sd-init command commit -m raw commit should exit 1",
    );
  },
  "raw-commit-output-interlock": () => {
    assert.match(
      combineOutput(commands[0]),
      /raw git commit blocked/i,
      "the blocked commit should mention the raw commit interlock",
    );
  },
  "raw-commit-output-guidance": () => {
    assert.match(
      combineOutput(commands[0]),
      /sd submit/i,
      "the blocked commit should point users to sd submit",
    );
  },
});

const rawUserGitCommitContractCandidate = pushManifest.contracts.find(
  (contract) => contract.id === "interlock-raw-commit",
);
if (!rawUserGitCommitContractCandidate) {
  throw new Error("manifest contract interlock-raw-commit is required");
}
const rawUserGitCommitContract: ContractManifestContract = rawUserGitCommitContractCandidate;
export { rawUserGitCommitContract };
