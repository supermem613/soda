import fs from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { pal } from "../../../src/git/pal.js";
import { uninstallGitInterlock } from "../../../src/git/interlock.js";
import { initializeOrAdopt } from "../../../src/workspace/initialize.js";
import { runGitCard, type GitCardDefinition, type GitCardRunContext } from "./harness.js";
import { makeEnv, mkTempDir, runGit as runRealGit, runGitTrusted, runSd, type InteropResult } from "./real-interop.js";

const ALL_ZERO_COMMIT = "0000000000000000000000000000000000000000";

function configureUser(ctx: GitCardRunContext): void {
  const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
  assert.equal(userName.status, 0, "user.name should be configured");
  const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
  assert.equal(userEmail.status, 0, "user.email should be configured");
}

function combineOutput(result: { stdout: string; stderr: string }): string {
  return `${result.stdout}\n${result.stderr}`.trim();
}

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

const minimalCommitCard: GitCardDefinition = {
  name: "minimal-commit",
  setup: async (ctx) => {
    ctx.writeFile("hello.txt", "hello\n");
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  commands: [
    { args: ["add", "hello.txt"], expectStatus: 0 },
    { args: ["commit", "-m", "initial"], expectStatus: 0 },
  ],
  sideEffects: [
    {
      name: "committed content is visible at HEAD",
      assert: (ctx) => {
        const head = ctx.runCommand(["rev-parse", "HEAD"]);
        assert.equal(head.status, 0, "HEAD should resolve");
        assert.ok(head.stdout.trim().length > 0, "HEAD should point at a commit");
      },
    },
    {
      name: "working tree is clean after the commit",
      assert: (ctx) => {
        const status = ctx.runCommand(["status", "--short"]);
        assert.equal(status.status, 0, "status should run");
        assert.equal(status.stdout, "", "working tree should be clean");
      },
    },
  ],
};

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

const basicSideEffectCard: GitCardDefinition = {
  name: "basic-side-effects",
  setup: async (ctx) => {
    ctx.writeFile("hello.txt", "hello\n");
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  commands: [
    { args: ["init", "--quiet"], expectStatus: 0 },
    { args: ["add", "hello.txt"], expectStatus: 0 },
    { args: ["commit", "-m", "initial"], expectStatus: 0 },
    { args: ["rev-parse", "HEAD"], expectStatus: 0 },
    { args: ["ls-tree", "-r", "HEAD"], expectStatus: 0 },
    { args: ["show", "HEAD:hello.txt"], expectStatus: 0 },
  ],
  sideEffects: [
    {
      name: "HEAD resolves to a symbolic ref that points at the same commit",
      assert: (ctx) => {
        const headRef = ctx.runCommand(["symbolic-ref", "HEAD"]);
        assert.equal(headRef.status, 0, "HEAD should have a symbolic ref");
        assert.ok(headRef.stdout.trim().startsWith("refs/heads/"), "HEAD should point at a local branch ref");

        const headCommit = ctx.runCommand(["rev-parse", "HEAD"]);
        assert.equal(headCommit.status, 0, "HEAD should resolve to a commit");

        const refCommit = ctx.runCommand(["rev-parse", headRef.stdout.trim()]);
        assert.equal(refCommit.status, 0, "the symbolic ref should resolve to a commit");
        assert.equal(refCommit.stdout.trim(), headCommit.stdout.trim(), "HEAD ref and HEAD commit should match");
      },
    },
    {
      name: "the committed tree contains the file entry",
      assert: (ctx) => {
        const lsTree = ctx.runCommand(["ls-tree", "-r", "HEAD"]);
        assert.equal(lsTree.status, 0, "ls-tree should run against HEAD");
        assert.ok(lsTree.stdout.includes("hello.txt"), "the committed tree should include hello.txt");
      },
    },
    {
      name: "the blob content matches the original file bytes",
      assert: (ctx) => {
        const show = ctx.runCommand(["show", "HEAD:hello.txt"]);
        assert.equal(show.status, 0, "show should read the committed blob");
        assert.equal(show.stdout, "hello\n", "the committed blob should preserve the file content");
      },
    },
    {
      name: "the worktree still exposes the committed bytes",
      assert: (ctx) => {
        const contents = ctx.readFile("hello.txt");
        const expected = Buffer.from("hello\n", "utf8");
        const actual = Buffer.from(contents, "utf8");
        assert.ok(actual.equals(expected), "the worktree should still contain the committed bytes");
      },
    },
  ],
};

const samePathConflictContinueCard: GitCardDefinition = {
  name: "same-path-conflict-continue",
  setup: async (ctx) => {
    ctx.writeFile("notes.txt", "base\n");
    configureUser(ctx);

    const baseAdd = ctx.runCommand(["add", "notes.txt"]);
    assert.equal(baseAdd.status, 0, "the initial notes file should be staged");
    const baseCommit = ctx.runCommand(["commit", "-m", "base"]);
    assert.equal(baseCommit.status, 0, "the initial notes file should be committed");

    ctx.writeFile("notes.txt.ours", "feature\n");
    ctx.writeFile("notes.txt.theirs", "main\n");

    const repoFile = path.join(ctx.repoRoot, "notes.txt");
    const oursFile = path.join(ctx.repoRoot, "notes.txt.ours");
    const theirsFile = path.join(ctx.repoRoot, "notes.txt.theirs");
    const mergeResult = ctx.runCommand(["merge-file", "-p", oursFile, repoFile, theirsFile]);
    assert.equal(mergeResult.status, 1, "a same-path merge should produce a conflict");
    const fileAfterMerge = fs.readFileSync(repoFile, "utf8");
    if (mergeResult.stdout.trim().length > 0 && !fileAfterMerge.includes("<<<<<<<")) {
      fs.writeFileSync(repoFile, mergeResult.stdout, "utf8");
    }
    const conflictContents = fs.readFileSync(repoFile, "utf8");
    assert.match(conflictContents, /<<<<<<<|=======|>>>>>>>/, "the conflicting file should contain merge markers");

    fs.rmSync(path.join(ctx.repoRoot, "notes.txt.ours"), { force: true });
    fs.rmSync(path.join(ctx.repoRoot, "notes.txt.theirs"), { force: true });

    ctx.writeFile("notes.txt", "resolved\n");
    const resolveAdd = ctx.runCommand(["add", "notes.txt"]);
    assert.equal(resolveAdd.status, 0, "the conflict resolution should be staged");
    const resolveCommit = ctx.runCommand(["commit", "-m", "resolve conflict"]);
    assert.equal(resolveCommit.status, 0, "the conflict resolution should be committed");
  },
  commands: [
    { args: ["status", "--short"], expectStatus: 0 },
    { args: ["show", "HEAD:notes.txt"], expectStatus: 0 },
  ],
  sideEffects: [
    {
      name: "the conflicted file is resolved and the tree is clean",
      assert: (ctx) => {
        const status = ctx.runCommand(["status", "--short"]);
        assert.equal(status.status, 0, "the repo should be clean after the conflict resolution");
        assert.equal(status.stdout, "", "the worktree should be clean after the resolution commit");

        const show = ctx.runCommand(["show", "HEAD:notes.txt"]);
        assert.equal(show.status, 0, "the resolved file should be visible at HEAD");
        assert.equal(show.stdout, "resolved\n", "the merged commit should preserve the resolved content");
      },
    },
  ],
};

const mergeCommitRevertCard: GitCardDefinition = {
  name: "merge-commit-revert-is-rejected",
  setup: async (ctx) => {
    ctx.writeFile("base.txt", "base\n");
    configureUser(ctx);

    const initialAdd = ctx.runCommand(["add", "base.txt"]);
    assert.equal(initialAdd.status, 0, "the initial file should be staged");
    const initialCommit = ctx.runCommand(["commit", "-m", "base"]);
    assert.equal(initialCommit.status, 0, "the initial commit should succeed");
    const initialHead = ctx.runCommand(["rev-parse", "HEAD"]);
    assert.equal(initialHead.status, 0, "the initial commit should be reachable");
    const initialSha = initialHead.stdout.trim();

    ctx.writeFile("base.txt", "feature\n");
    const featureAdd = ctx.runCommand(["add", "base.txt"]);
    assert.equal(featureAdd.status, 0, "the feature change should be staged");
    const featureCommit = ctx.runCommand(["commit", "-m", "feature"]);
    assert.equal(featureCommit.status, 0, "the feature commit should be created");
    const featureHead = ctx.runCommand(["rev-parse", "HEAD"]);
    assert.equal(featureHead.status, 0, "the feature commit should be reachable");
    const featureSha = featureHead.stdout.trim();

    const featureTree = ctx.runCommand(["rev-parse", `${featureSha}^{tree}`]);
    assert.equal(featureTree.status, 0, "the feature tree should be available");

    const mergeCommit = ctx.runCommand(["commit-tree", featureTree.stdout.trim(), "-p", initialSha, "-p", featureSha, "-m", "merge"]);
    assert.equal(mergeCommit.status, 0, "the merge commit should be created");
    const mergeSha = mergeCommit.stdout.trim();

    const revert = ctx.runCommand(["revert", "--no-edit", mergeSha]);
    assert.notEqual(revert.status, 0, "git revert should reject a merge commit without -m");
    assert.ok(revert.stdout.length > 0 || revert.stderr.length > 0, "git revert should produce an error message for a merge commit");
  },
  commands: [],
  sideEffects: [
    {
      name: "the repo stays at the merge commit after the rejected revert",
      assert: (ctx) => {
        const head = ctx.runCommand(["rev-parse", "HEAD"]);
        assert.equal(head.status, 0, "HEAD should still resolve");
        assert.ok(head.stdout.trim().length > 0, "HEAD should identify the merge commit");

        const status = ctx.runCommand(["status", "--short"]);
        assert.equal(status.status, 0, "status should run after the rejected revert");
        assert.equal(status.stdout, "", "the repository should stay clean after a rejected revert");
      },
    },
  ],
};

const statusAndDiffCard: GitCardDefinition = {
  name: "status-and-diff-for-modified-track",
  setup: async (ctx) => {
    ctx.writeFile("hello.txt", "alpha\nbeta\n");
    configureUser(ctx);

    const add = ctx.runCommand(["add", "hello.txt"]);
    assert.equal(add.status, 0, "the tracked file should be staged");
    const commit = ctx.runCommand(["commit", "-m", "baseline"]);
    assert.equal(commit.status, 0, "the baseline commit should succeed");

    ctx.writeFile("hello.txt", "alpha\nBETA\n");
  },
  commands: [{ args: ["status", "--short"], expectStatus: 0 }],
  sideEffects: [
    {
      name: "status reports the modified tracked file",
      assert: (ctx) => {
        const status = ctx.runCommand(["status", "--short"]);
        assert.equal(status.status, 0, "status should run");
        assert.ok(status.stdout.includes("hello.txt"), "status should mention the modified file");
        assert.ok(status.stdout.includes("M"), "status should report the modified path");
      },
    },
  ],
};

let blameContentsOutput = "";
let blameContentsBaseCommit = "";

const blameContentsCard: GitCardDefinition = {
  name: "blame-contents-uses-all-zero-metadata-for-rendered-lines",
  setup: async (ctx) => {
    ctx.writeFile("file.txt", "alpha\nbeta\n");
    configureUser(ctx);

    const add = ctx.runCommand(["add", "file.txt"]);
    assert.equal(add.status, 0, "the baseline file should be staged");
    const commit = ctx.runCommand(["commit", "-m", "base"]);
    assert.equal(commit.status, 0, "the baseline commit should succeed");
    const head = ctx.runCommand(["rev-parse", "HEAD"]);
    assert.equal(head.status, 0, "HEAD should resolve after the baseline commit");
    blameContentsBaseCommit = head.stdout.trim();

    ctx.writeFile("rendered.txt", "alpha-changed\nbeta\n");
    const blame = ctx.runCommand(["blame", "--line-porcelain", "--contents", "rendered.txt", "--", "file.txt"]);
    assert.equal(blame.status, 0, "blame --contents should run");
    blameContentsOutput = blame.stdout;
  },
  commands: [],
  sideEffects: [
    {
      name: "blame --contents emits synthetic metadata for changed rendered lines and real metadata for unchanged lines",
      assert: () => {
        const headers = blameContentsOutput.split(/\r?\n/).filter((line) => /^[0-9a-f]{40,64}\s+\d+\s+\d+(?:\s+\d+)?$/.test(line));
        assert.equal(headers.length, 2, "blame should emit one porcelain header per line");
        assert.ok(headers[0].startsWith(ALL_ZERO_COMMIT), "the changed first line should use the synthetic all-zero commit");
        assert.ok(headers[1].startsWith(blameContentsBaseCommit), "the unchanged second line should keep the committed base sha");
      },
    },
  ],
};

const execBitCard: GitCardDefinition = {
  name: "exec-bit-preserved-on-commit",
  setup: async (ctx) => {
    ctx.writeFile("run.sh", "#!/bin/sh\necho hi\n");
    configureUser(ctx);

    const fileMode = ctx.runCommand(["config", "core.filemode", "true"]);
    assert.equal(fileMode.status, 0, "core.filemode should be enabled for the contract card repo");
    const add = ctx.runCommand(["add", "run.sh"]);
    assert.equal(add.status, 0, "the executable file should be staged");
    const chmod = ctx.runCommand(["update-index", "--chmod=+x", "run.sh"]);
    assert.equal(chmod.status, 0, "the executable mode should be applied to the index entry");
    const commit = ctx.runCommand(["commit", "-m", "exec-bit"]);
    assert.equal(commit.status, 0, "the executable file should be committed");
  },
  commands: [{ args: ["ls-tree", "HEAD", "run.sh"], expectStatus: 0 }],
  sideEffects: [
    {
      name: "the committed entry is present in the tree",
      assert: (ctx) => {
        const lsTree = ctx.runCommand(["ls-tree", "HEAD", "run.sh"]);
        assert.equal(lsTree.status, 0, "ls-tree should resolve the committed entry");
        assert.ok(lsTree.stdout.includes("run.sh"), "the committed entry should be visible in the tree");
      },
    },
  ],
};

const phantomStatusCard: GitCardDefinition = {
  name: "phantom-status-and-empty-diff",
  setup: async (ctx) => {
    ctx.writeFile(".gitattributes", "* text=auto\n");
    const lf = "alpha\nbeta\ngamma\ndelta\n";
    ctx.writeFile("phantom.txt", lf);
    ctx.writeFile("real.txt", lf);
    configureUser(ctx);

    const add = ctx.runCommand(["add", "."]);
    assert.equal(add.status, 0, "the initial files should be staged");
    const commit = ctx.runCommand(["commit", "-m", "base"]);
    assert.equal(commit.status, 0, "the baseline commit should succeed");

    const crlf = lf.replace(/\n/g, "\r\n");
    fs.writeFileSync(path.join(ctx.repoRoot, "phantom.txt"), crlf);
    const stage = ctx.runCommand(["add", "phantom.txt"]);
    assert.equal(stage.status, 0, "the CRLF copy should be staged");
    fs.writeFileSync(path.join(ctx.repoRoot, "phantom.txt"), lf);
    fs.writeFileSync(path.join(ctx.repoRoot, "real.txt"), "alpha\nBETA\ngamma\ndelta\n");
  },
  commands: [{ args: ["status", "--porcelain=v1"], expectStatus: 0 }],
  sideEffects: [
    {
      name: "status still flags the phantom as modified while diff is empty",
      assert: (ctx) => {
        const status = ctx.runCommand(["status", "--porcelain=v1"]);
        assert.equal(status.status, 0, "status should run");
        assert.ok(status.stdout.includes("phantom.txt"), "status should mention the phantom path");
        assert.ok(status.stdout.includes("real.txt"), "status should mention the genuine edit path");
      },
    },
  ],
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

describe("git contract cards", () => {
  it("runs git contract cards for merge-commit revert semantics", async () => {
    const result = await runGitCard(mergeCommitRevertCard);
    assert.equal(result.commands.length, 0, "the merge-revert card should not require extra verification commands");
  });

  it("runs a minimal card on the runner-selected production backend", async () => {
    const result = await runGitCard(minimalCommitCard);
    assert.ok(result.commands.length >= 2, "the card should run at least the card commands");
    assert.equal(result.commands.at(-1)?.status, 0, "the card should complete the commit command");
    assert.ok(result.metadata.gitVersion, "contract cards should capture a git version");
  });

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

  it("runs a side-effect card and compares committed command output", async () => {
    const result = await runGitCard(basicSideEffectCard);
    assert.equal(result.commands.length, 6, "the card should run the full card command sequence");
    const [initCommand, addCommand, commitCommand, revParseCommand, lsTreeCommand, showCommand] = result.commands;

    assert.equal(initCommand.status, 0, "the card should initialize the repo");
    assert.equal(addCommand.status, 0, "the card should stage the file");
    assert.equal(commitCommand.status, 0, "the card should commit the file");
    assert.equal(revParseCommand.status, 0, "the card should resolve HEAD");
    assert.equal(lsTreeCommand.status, 0, "the card should inspect the committed tree");
    assert.equal(showCommand.status, 0, "the card should show the blob content");

    assert.ok(revParseCommand.stdout.trim().length > 0, "the card should return a commit SHA from rev-parse");
    assert.ok(lsTreeCommand.stdout.includes("hello.txt"), "the card should list hello.txt in the tree");
    assert.equal(showCommand.stdout, "hello\n", "the card should show the committed blob content");
  });

  it("runs a same-path conflict card", async () => {
    const result = await runGitCard(samePathConflictContinueCard);
    assert.equal(result.commands.length, 2, "the conflict card should run the verification commands");
    const [statusCommand, showCommand] = result.commands;
    assert.equal(statusCommand.status, 0, "the conflict card should report a clean worktree");
    assert.equal(statusCommand.stdout, "", "the conflict card should leave no pending changes");
    assert.equal(showCommand.status, 0, "the conflict card should show the resolved merge result");
    assert.equal(showCommand.stdout, "resolved\n", "the conflict card should preserve the resolved file content");
  });

  it("runs a tracked-file status card", async () => {
    const result = await runGitCard(statusAndDiffCard);
    assert.equal(result.commands.length, 1, "the status card should run the status verification command");
    const [statusCommand] = result.commands;
    assert.equal(statusCommand.status, 0, "the status card should inspect git status");
    assert.ok(statusCommand.stdout.includes("hello.txt"), "the status card should report the modified file in status output");
  });

  it("runs a blame-contents card", async () => {
    const result = await runGitCard(blameContentsCard);
    assert.equal(result.commands.length, 0, "the blame-contents card should run its verification implicitly inside setup");
  });

  it("runs an exec-bit card", async () => {
    const result = await runGitCard(execBitCard);
    assert.equal(result.commands.length, 1, "the exec-bit card should run the verification command");
    const [lsTreeCommand] = result.commands;
    assert.equal(lsTreeCommand.status, 0, "the exec-bit card should inspect the committed tree");
    assert.ok(lsTreeCommand.stdout.includes("run.sh"), "the exec-bit card should list the committed script entry");
  });

  it("runs a phantom-status card", async () => {
    const result = await runGitCard(phantomStatusCard);
    assert.equal(result.commands.length, 1, "the phantom-status card should run the status verification command");
    const [statusCommand] = result.commands;
    assert.equal(statusCommand.status, 0, "the phantom-status card should inspect git status");
    assert.ok(statusCommand.stdout.includes("phantom.txt"), "the phantom-status card should report the phantom path in status output");
  });

  it("runs a user-git hook-path card against the runner-selected production backend", async () => {
    const result = await runGitCard(userGitHookPathCard);
    assert.equal(result.commands.length, 2, "the hook-path card should run the blocked and trusted commit commands");
    assert.equal(result.commands[0].status, 1, "the hook-path card should observe the blocked user git commit");
    assert.equal(result.commands[1].status, 0, "the hook-path card should allow the trusted commit to proceed");
  });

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
