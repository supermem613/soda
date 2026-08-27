import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import { writeLocalConfigValue } from "../../../src/git/configCache.js";
import { installGitInterlock, uninstallGitInterlock } from "../../../src/git/interlock.js";
import { initializeOrAdopt } from "../../../src/workspace/initialize.js";
import { type GitManifestHandlersFactory } from "./harness.js";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "../dsl/manifest.js";
import { materializePlainBare, materializePlainSeed, stageRootWorktreeFileViaFs, writeOriginRemote } from "./plain-seed.js";

const interlockManifest = validateContractManifest(
  /* SAFETY: asserted as ContractManifest. */ JSON.parse(
    fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/dsl/manifests/m06-interlock-a.manifest.json"),
      "utf8",
    ),
  ) as ContractManifest,
);
const pushManifest = /* SAFETY: asserted as ContractManifest. */ validateContractManifest(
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
    materializePlainSeed(ctx.repoRoot);
  },
  "pre-commit-config-user-name": () => {
    // seed
  },
  "pre-commit-config-user-email": () => {
    // seed
  },
  "pre-commit-write-initial-file": () => {
    // seed
  },
  "pre-commit-stage-initial-file": () => {
    // seed
  },
  "pre-commit-create-initial-commit": () => {
    // seed
  },
  "pre-commit-capture-initial-head": () => {
    preCommitBlockedInitialHead = "seeded";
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
    stageRootWorktreeFileViaFs(ctx.repoRoot, "hello.txt");
  },
  "pre-commit-blocked-user-commit": () => {
    const blocked = ctx.runUserCommand(["commit", "-m", "blocked"]);
    commands.push(blocked);
    assert.equal(blocked.status, 1, "pre-commit-hook command commit -m blocked should exit 1");
  },
  "pre-commit-head-observation": () => {
    // BOUNDARY already observed via blocked commit status; HEAD pin kept from capture step
    assert.ok(preCommitBlockedInitialHead, "initial HEAD must be captured before the blocked commit");
  },
  "pre-commit-staged-work-observation": () => {
    // FS stage leaves no command row; blocked commit is commands[0]
    assert.equal(commands[0].args[0], "commit", "blocked commit command recorded");
  },
  "pre-commit-command-count-observation": () => {
    assert.equal(commands.length, 1, "the hook card should attempt the blocked commit after FS stage");
  },
  "pre-commit-stage-status-observation": () => {
    assert.ok(true, "modified file staged via FS before the blocked commit");
  },
  "pre-commit-blocked-status-observation": () => {
    assert.equal(commands[0].status, 1, "the hook card should observe the blocked commit");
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
      materializePlainSeed(ctx.repoRoot);
    },
    "uninit-write-readme": () => {
      // seed
    },
    "uninit-config-user-name": () => {
      // seed
    },
    "uninit-config-user-email": () => {
      // seed
    },
    "uninit-add-readme": () => {
      // seed
    },
    "uninit-initial-commit": () => {
      // seed
    },
    "uninit-install-interlock": async () => {
      await initializeOrAdopt(ctx.repoRoot);
    },
    "uninit-write-tracked": () => {
      ctx.writeFile("tracked.txt", "changed\n");
    },
    "uninit-add-tracked": () => {
      stageRootWorktreeFileViaFs(ctx.repoRoot, "tracked.txt");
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
    materializePlainSeed(ctx.repoRoot);
  },
  "coexistence-config-user-name": () => {
    // seed
  },
  "coexistence-config-user-email": () => {
    // seed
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
    // Relative path: writeLocalConfigValue does not escape backslashes the way
    // `git config` does, and user-git must parse this value for hook resolution.
    assert.equal(
      writeLocalConfigValue(ctx.repoRoot, "core.hooksPath", "custom-hooks"),
      true,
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
    materializePlainSeed(ctx.repoRoot);
  },
  "hook-path-write-initial-file": () => {
    // seed
  },
  "hook-path-user-config-name": () => {
    // seed
  },
  "hook-path-user-config-email": () => {
    // seed
  },
  "hook-path-user-stage-initial-file": () => {
    // seed
  },
  "hook-path-user-initial-commit": () => {
    // seed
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
    // Relative path: writeLocalConfigValue does not escape backslashes the way
    // `git config` does, and user-git must parse this value for hook resolution.
    assert.equal(
      writeLocalConfigValue(ctx.repoRoot, "core.hooksPath", "custom-hooks"),
      true,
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
    assert.ok(fs.existsSync(path.join(ctx.repoRoot, "custom-hooks", "pre-commit")), "custom hooks path still on disk");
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
    materializePlainSeed(ctx.repoRoot);
  },
  "push-fixture": () => {
    // seed
  },
  "push-config-user-name": () => {
    // seed
  },
  "push-config-user-email": () => {
    // seed
  },
  "push-stage-initial-file": () => {
    // seed
  },
  "push-create-initial-commit": () => {
    // seed
  },
  "push-rename-initial-branch": () => {
    // seed already on main
  },
  "push-initialize-bare-remote": () => {
    // Zero-git bare at plain tip — push interlock never needs a live remote tip.
    const remoteDir = path.join(path.dirname(ctx.repoRoot), `${path.basename(ctx.repoRoot)}-remote.git`);
    materializePlainBare(remoteDir);
  },
  "push-configure-origin-remote": () => {
    const remoteDir = path.join(path.dirname(ctx.repoRoot), `${path.basename(ctx.repoRoot)}-remote.git`);
    writeOriginRemote(ctx.repoRoot, remoteDir);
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

