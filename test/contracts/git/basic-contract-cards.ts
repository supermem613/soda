import fs from "node:fs";
import path from "node:path";
import { strict as assert } from "node:assert";
import {
  type GitManifestHandlersFactory,
} from "./harness.js";
import {
  validateContractManifest,
  type ContractManifest,
  type ContractManifestContract,
} from "../dsl/manifest.js";

const ALL_ZERO_COMMIT = "0000000000000000000000000000000000000000";

const basicManifest = validateContractManifest(
  JSON.parse(
    fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/dsl/manifests/m03-basic-b.manifest.json"),
      "utf8",
    ),
  ) as ContractManifest,
);

const basicStatusManifest = validateContractManifest(
  JSON.parse(
    fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/dsl/manifests/m04-basic-c.manifest.json"),
      "utf8",
    ),
  ) as ContractManifest,
);
const basicStatusTrackedFileContractCandidate = basicStatusManifest.contracts.find(
  (contract) => contract.id === "basic-status-tracked-file",
);
if (!basicStatusTrackedFileContractCandidate) {
  throw new Error("manifest contract basic-status-tracked-file is required");
}
const basicStatusTrackedFileContract: ContractManifestContract = basicStatusTrackedFileContractCandidate;
export { basicStatusTrackedFileContract };

const basicMinimalContractCandidate = basicManifest.contracts.find(
  (contract) => contract.id === "basic-minimal",
);
if (!basicMinimalContractCandidate) {
  throw new Error("manifest contract basic-minimal is required");
}
const basicMinimalContract: ContractManifestContract = basicMinimalContractCandidate;
export { basicMinimalContract };

const basicPhantomContractCandidate = basicManifest.contracts.find(
  (contract) => contract.id === "basic-phantom",
);
if (!basicPhantomContractCandidate) {
  throw new Error("manifest contract basic-phantom is required");
}
const basicPhantomContract: ContractManifestContract = basicPhantomContractCandidate;
export { basicPhantomContract };

const basicSideEffectContractCandidate = basicManifest.contracts.find(
  (contract) => contract.id === "basic-side-effect",
);
if (!basicSideEffectContractCandidate) {
  throw new Error("manifest contract basic-side-effect is required");
}
const basicSideEffectContract: ContractManifestContract = basicSideEffectContractCandidate;
export { basicSideEffectContract };

const basicStagedDiffContractCandidate = basicManifest.contracts.find(
  (contract) => contract.id === "basic-staged-diff",
);
if (!basicStagedDiffContractCandidate) {
  throw new Error("manifest contract basic-staged-diff is required");
}
const basicStagedDiffContract: ContractManifestContract = basicStagedDiffContractCandidate;
export { basicStagedDiffContract };

const basicBlameManifest = validateContractManifest(
  JSON.parse(
    fs.readFileSync(
      path.resolve(process.cwd(), "test/contracts/dsl/manifests/m02-basic-a.manifest.json"),
      "utf8",
    ),
  ) as ContractManifest,
);
const basicBlameContractCandidate = basicBlameManifest.contracts.find(
  (contract) => contract.id === "basic-blame",
);
if (!basicBlameContractCandidate) {
  throw new Error("manifest contract basic-blame is required");
}
const basicBlameContract: ContractManifestContract = basicBlameContractCandidate;
export { basicBlameContract };

const basicConflictContractCandidate = basicBlameManifest.contracts.find(
  (contract) => contract.id === "basic-conflict",
);
if (!basicConflictContractCandidate) {
  throw new Error("manifest contract basic-conflict is required");
}
const basicConflictContract: ContractManifestContract = basicConflictContractCandidate;
export { basicConflictContract };

const basicExecBitContractCandidate = basicBlameManifest.contracts.find(
  (contract) => contract.id === "basic-exec-bit",
);
if (!basicExecBitContractCandidate) {
  throw new Error("manifest contract basic-exec-bit is required");
}
const basicExecBitContract: ContractManifestContract = basicExecBitContractCandidate;
export { basicExecBitContract };

const basicMergeRevertContractCandidate = basicBlameManifest.contracts.find(
  (contract) => contract.id === "basic-merge-revert",
);
if (!basicMergeRevertContractCandidate) {
  throw new Error("manifest contract basic-merge-revert is required");
}
const basicMergeRevertContract: ContractManifestContract = basicMergeRevertContractCandidate;
export { basicMergeRevertContract };

export const minimalCommitHandlers: GitManifestHandlersFactory = (ctx, commands) => ({
  "minimal.init": () => {
    const init = ctx.runCommand(["init"]);
    assert.equal(init.status, 0, "git init should succeed for contract cards");
  },
  "minimal.write-hello": () => {
    ctx.writeFile("hello.txt", "hello\n");
  },
  "minimal.config-user-name": () => {
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
  },
  "minimal.config-user-email": () => {
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  "minimal.add-hello": () => {
    const add = ctx.runCommand(["add", "hello.txt"]);
    commands.push(add);
    assert.equal(add.status, 0, "minimal-commit command add hello.txt should exit 0");
  },
  "minimal.commit-initial": () => {
    const commit = ctx.runCommand(["commit", "-m", "initial"]);
    commands.push(commit);
    assert.equal(commit.status, 0, "minimal-commit command commit -m initial should exit 0");
  },
  "minimal.observe-head": () => {
    const head = ctx.runCommand(["rev-parse", "HEAD"]);
    assert.equal(head.status, 0, "HEAD should resolve");
    assert.ok(head.stdout.trim().length > 0, "HEAD should point at a commit");
  },
  "minimal.observe-clean-worktree": () => {
    const status = ctx.runCommand(["status", "--short"]);
    assert.equal(status.status, 0, "status should run");
    assert.equal(status.stdout, "", "working tree should be clean");
  },
  "minimal.capture-git-version": () => {
    void ctx.metadata.gitVersion;
  },
});

export const basicSideEffectHandlers: GitManifestHandlersFactory = (ctx, commands) => {
  let savedHeadRef = "";
  let savedHeadCommit = "";

  return {
    "side-effect.init": () => {
      const init = ctx.runCommand(["init"]);
      assert.equal(init.status, 0, "git init should succeed for contract cards");
    },
    "side-effect.write-hello": () => {
      ctx.writeFile("hello.txt", "hello\n");
    },
    "side-effect.config-user-name": () => {
      const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
      assert.equal(userName.status, 0, "user.name should be configured");
    },
    "side-effect.config-user-email": () => {
      const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
      assert.equal(userEmail.status, 0, "user.email should be configured");
    },
    "side-effect.product-init": () => {
      const init = ctx.runCommand(["init", "--quiet"]);
      commands.push(init);
      assert.equal(init.status, 0, "basic-side-effects command init --quiet should exit 0");
    },
    "side-effect.product-add": () => {
      const add = ctx.runCommand(["add", "hello.txt"]);
      commands.push(add);
      assert.equal(add.status, 0, "basic-side-effects command add hello.txt should exit 0");
    },
    "side-effect.product-commit": () => {
      const commit = ctx.runCommand(["commit", "-m", "initial"]);
      commands.push(commit);
      assert.equal(commit.status, 0, "basic-side-effects command commit -m initial should exit 0");
    },
    "side-effect.product-rev-parse": () => {
      const revParse = ctx.runCommand(["rev-parse", "HEAD"]);
      commands.push(revParse);
      assert.equal(revParse.status, 0, "basic-side-effects command rev-parse HEAD should exit 0");
    },
    "side-effect.product-ls-tree": () => {
      const lsTree = ctx.runCommand(["ls-tree", "-r", "HEAD"]);
      commands.push(lsTree);
      assert.equal(lsTree.status, 0, "basic-side-effects command ls-tree -r HEAD should exit 0");
    },
    "side-effect.product-show": () => {
      const show = ctx.runCommand(["show", "HEAD:hello.txt"]);
      commands.push(show);
      assert.equal(show.status, 0, "basic-side-effects command show HEAD:hello.txt should exit 0");
    },
    "side-effect.observe-symbolic-head": () => {
      const headRef = ctx.runCommand(["symbolic-ref", "HEAD"]);
      assert.equal(headRef.status, 0, "HEAD should have a symbolic ref");
      assert.ok(headRef.stdout.trim().startsWith("refs/heads/"), "HEAD should point at a local branch ref");
      savedHeadRef = headRef.stdout.trim();
    },
    "side-effect.observe-head-commit": () => {
      const headCommit = ctx.runCommand(["rev-parse", "HEAD"]);
      assert.equal(headCommit.status, 0, "HEAD should resolve to a commit");
      savedHeadCommit = headCommit.stdout.trim();
    },
    "side-effect.observe-symbolic-commit": () => {
      const refCommit = ctx.runCommand(["rev-parse", savedHeadRef]);
      assert.equal(refCommit.status, 0, "the symbolic ref should resolve to a commit");
      assert.equal(refCommit.stdout.trim(), savedHeadCommit, "HEAD ref and HEAD commit should match");
    },
    "side-effect.observe-tree": () => {
      const lsTree = ctx.runCommand(["ls-tree", "-r", "HEAD"]);
      assert.equal(lsTree.status, 0, "ls-tree should run against HEAD");
      assert.ok(lsTree.stdout.includes("hello.txt"), "the committed tree should include hello.txt");
    },
    "side-effect.observe-blob": () => {
      const show = ctx.runCommand(["show", "HEAD:hello.txt"]);
      assert.equal(show.status, 0, "show should read the committed blob");
      assert.equal(show.stdout, "hello\n", "the committed blob should preserve the file content");
    },
    "side-effect.observe-worktree-bytes": () => {
      const contents = ctx.readFile("hello.txt");
      const expected = Buffer.from("hello\n", "utf8");
      const actual = Buffer.from(contents, "utf8");
      assert.ok(actual.equals(expected), "the worktree should still contain the committed bytes");
    },
  };
};

export const samePathConflictContinueHandlers: GitManifestHandlersFactory = (ctx, commands) => {
  let mergeResultStdout = "";
  let fileAfterMerge = "";

  return {
    "conflict-init": () => {
      const init = ctx.runCommand(["init"]);
      assert.equal(init.status, 0, "git init should succeed for contract cards");
    },
    "conflict-write-base": () => {
      ctx.writeFile("notes.txt", "base\n");
    },
    "conflict-config-user-name": () => {
      const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
      assert.equal(userName.status, 0, "user.name should be configured");
    },
    "conflict-config-user-email": () => {
      const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
      assert.equal(userEmail.status, 0, "user.email should be configured");
    },
    "conflict-stage-base": () => {
      const baseAdd = ctx.runCommand(["add", "notes.txt"]);
      assert.equal(baseAdd.status, 0, "the initial notes file should be staged");
    },
    "conflict-commit-base": () => {
      const baseCommit = ctx.runCommand(["commit", "-m", "base"]);
      assert.equal(baseCommit.status, 0, "the initial notes file should be committed");
    },
    "conflict-write-ours": () => {
      ctx.writeFile("notes.txt.ours", "feature\n");
    },
    "conflict-write-theirs": () => {
      ctx.writeFile("notes.txt.theirs", "main\n");
    },
    "conflict-produce-markers": () => {
      const repoFile = path.join(ctx.repoRoot, "notes.txt");
      const oursFile = path.join(ctx.repoRoot, "notes.txt.ours");
      const theirsFile = path.join(ctx.repoRoot, "notes.txt.theirs");
      const mergeResult = ctx.runCommand(["merge-file", "-p", oursFile, repoFile, theirsFile]);
      assert.equal(mergeResult.status, 1, "a same-path merge should produce a conflict");
      mergeResultStdout = mergeResult.stdout;
    },
    "conflict-read-merged-file": () => {
      const repoFile = path.join(ctx.repoRoot, "notes.txt");
      fileAfterMerge = fs.readFileSync(repoFile, "utf8");
    },
    "conflict-normalize-merged-file": () => {
      const repoFile = path.join(ctx.repoRoot, "notes.txt");
      if (mergeResultStdout.trim().length > 0 && !fileAfterMerge.includes("<<<<<<<")) {
        fs.writeFileSync(repoFile, mergeResultStdout, "utf8");
      }
    },
    "conflict-assert-markers": () => {
      const repoFile = path.join(ctx.repoRoot, "notes.txt");
      const conflictContents = fs.readFileSync(repoFile, "utf8");
      assert.match(conflictContents, /<<<<<<<|=======|>>>>>>>/, "the conflicting file should contain merge markers");
    },
    "conflict-remove-ours": () => {
      fs.rmSync(path.join(ctx.repoRoot, "notes.txt.ours"), { force: true });
    },
    "conflict-remove-theirs": () => {
      fs.rmSync(path.join(ctx.repoRoot, "notes.txt.theirs"), { force: true });
    },
    "conflict-write-resolution": () => {
      ctx.writeFile("notes.txt", "resolved\n");
    },
    "conflict-stage-resolution": () => {
      const resolveAdd = ctx.runCommand(["add", "notes.txt"]);
      assert.equal(resolveAdd.status, 0, "the conflict resolution should be staged");
    },
    "conflict-commit-resolution": () => {
      const resolveCommit = ctx.runCommand(["commit", "-m", "resolve conflict"]);
      assert.equal(resolveCommit.status, 0, "the conflict resolution should be committed");
    },
    "conflict-command-status": () => {
      const status = ctx.runCommand(["status", "--short"]);
      commands.push(status);
      assert.equal(status.status, 0, "the conflict card should report a clean worktree");
    },
    "conflict-command-show": () => {
      const show = ctx.runCommand(["show", "HEAD:notes.txt"]);
      commands.push(show);
      assert.equal(show.status, 0, "the conflict card should show the resolved merge result");
    },
    "conflict-observe-clean-status": () => {
      const status = ctx.runCommand(["status", "--short"]);
      assert.equal(status.status, 0, "the repo should be clean after the conflict resolution");
      assert.equal(status.stdout, "", "the worktree should be clean after the resolution commit");
    },
    "conflict-observe-resolved-content": () => {
      const show = ctx.runCommand(["show", "HEAD:notes.txt"]);
      assert.equal(show.status, 0, "the resolved file should be visible at HEAD");
      assert.equal(show.stdout, "resolved\n", "the merged commit should preserve the resolved content");
    },
  };
};

export const mergeCommitRevertHandlers: GitManifestHandlersFactory = (ctx) => {
  let mergeSha = "";

  return {
    "revert-init": () => {
      const init = ctx.runCommand(["init"]);
      assert.equal(init.status, 0, "git init should succeed for contract cards");
    },
    "revert-write-base": () => {
      ctx.writeFile("base.txt", "base\n");
    },
    "revert-config-user-name": () => {
      const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
      assert.equal(userName.status, 0, "user.name should be configured");
    },
    "revert-config-user-email": () => {
      const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
      assert.equal(userEmail.status, 0, "user.email should be configured");
    },
    "revert-stage-base": () => {
      const initialAdd = ctx.runCommand(["add", "base.txt"]);
      assert.equal(initialAdd.status, 0, "the initial file should be staged");
    },
    "revert-commit-base": () => {
      const initialCommit = ctx.runCommand(["commit", "-m", "base"]);
      assert.equal(initialCommit.status, 0, "the initial commit should succeed");
    },
    "revert-write-feature": () => {
      ctx.writeFile("base.txt", "feature\n");
    },
    "revert-stage-feature": () => {
      const featureAdd = ctx.runCommand(["add", "base.txt"]);
      assert.equal(featureAdd.status, 0, "the feature change should be staged");
    },
    "revert-commit-feature": () => {
      const featureCommit = ctx.runCommand(["commit", "-m", "feature"]);
      assert.equal(featureCommit.status, 0, "the feature commit should be created");
    },
    "revert-create-merge": () => {
      const mergeCommit = ctx.runCommand(["commit-tree", "HEAD^{tree}", "-p", "HEAD~1", "-p", "HEAD", "-m", "merge"]);
      assert.equal(mergeCommit.status, 0, "the merge commit should be created");
      mergeSha = mergeCommit.stdout.trim();
    },
    "revert-reject-merge": () => {
      const revert = ctx.runCommand(["revert", "--no-edit", mergeSha]);
      assert.notEqual(revert.status, 0, "git revert should reject a merge commit without -m");
      assert.ok(revert.stdout.length > 0 || revert.stderr.length > 0, "git revert should produce an error message for a merge commit");
    },
    "revert-observe-head": () => {
      const head = ctx.runCommand(["rev-parse", "HEAD"]);
      assert.equal(head.status, 0, "HEAD should still resolve");
      assert.ok(head.stdout.trim().length > 0, "HEAD should identify the merge commit");
    },
    "revert-observe-clean-status": () => {
      const status = ctx.runCommand(["status", "--short"]);
      assert.equal(status.status, 0, "status should run after the rejected revert");
      assert.equal(status.stdout, "", "the repository should stay clean after a rejected revert");
    },
  };
};

export const statusAndDiffHandlers: GitManifestHandlersFactory = (ctx, commands) => ({
  "basic-status-harness-init": () => {
    const init = ctx.runCommand(["init"]);
    assert.equal(init.status, 0, "git init should succeed for contract cards");
  },
  "basic-status-write-baseline": () => {
    ctx.writeFile("hello.txt", "alpha\nbeta\n");
  },
  "basic-status-config-user-name": () => {
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
  },
  "basic-status-config-user-email": () => {
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  "basic-status-stage-baseline": () => {
    const add = ctx.runCommand(["add", "hello.txt"]);
    assert.equal(add.status, 0, "the tracked file should be staged");
  },
  "basic-status-commit-baseline": () => {
    const commit = ctx.runCommand(["commit", "-m", "baseline"]);
    assert.equal(commit.status, 0, "the baseline commit should succeed");
  },
  "basic-status-write-modified": () => {
    ctx.writeFile("hello.txt", "alpha\nBETA\n");
  },
  "basic-status-command-observation": () => {
    const status = ctx.runCommand(["status", "--short"]);
    commands.push(status);
    assert.equal(status.status, 0, "status should run");
  },
  "basic-status-side-effect-observation": () => {
    const status = ctx.runCommand(["status", "--short"]);
    assert.equal(status.status, 0, "status should run");
    assert.ok(status.stdout.includes("hello.txt"), "status should mention the modified file");
    assert.ok(status.stdout.includes("M"), "status should report the modified path");
  },
  "basic-status-test-assertions": () => {},
});

export const blameContentsHandlers: GitManifestHandlersFactory = (ctx) => {
  let blameContentsOutput = "";
  let blameContentsBaseCommit = "";

  return {
    "blame-init": () => {
      const init = ctx.runCommand(["init"]);
      assert.equal(init.status, 0, "git init should succeed for contract cards");
    },
    "blame-write-baseline": () => {
      ctx.writeFile("file.txt", "alpha\nbeta\n");
    },
    "blame-config-user-name": () => {
      const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
      assert.equal(userName.status, 0, "user.name should be configured");
    },
    "blame-config-user-email": () => {
      const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
      assert.equal(userEmail.status, 0, "user.email should be configured");
    },
    "blame-stage-baseline": () => {
      const add = ctx.runCommand(["add", "file.txt"]);
      assert.equal(add.status, 0, "the baseline file should be staged");
    },
    "blame-commit-baseline": () => {
      const commit = ctx.runCommand(["commit", "-m", "base"]);
      assert.equal(commit.status, 0, "the baseline commit should succeed");
    },
    "blame-observe-baseline-head": () => {
      const head = ctx.runCommand(["rev-parse", "HEAD"]);
      assert.equal(head.status, 0, "HEAD should resolve after the baseline commit");
      blameContentsBaseCommit = head.stdout.trim();
    },
    "blame-write-rendered": () => {
      ctx.writeFile("rendered.txt", "alpha-changed\nbeta\n");
    },
    "blame-rendered-contents": () => {
      const blame = ctx.runCommand(["blame", "--line-porcelain", "--contents", "rendered.txt", "--", "file.txt"]);
      assert.equal(blame.status, 0, "blame --contents should run");
      blameContentsOutput = blame.stdout;
    },
    "blame-assert-porcelain-metadata": () => {
      const headers = blameContentsOutput.split(/\r?\n/).filter((line) => /^[0-9a-f]{40,64}\s+\d+\s+\d+(?:\s+\d+)?$/.test(line));
      assert.equal(headers.length, 2, "blame should emit one porcelain header per line");
      assert.ok(headers[0].startsWith(ALL_ZERO_COMMIT), "the changed first line should use the synthetic all-zero commit");
      assert.ok(headers[1].startsWith(blameContentsBaseCommit), "the unchanged second line should keep the committed base sha");
    },
  };
};

export const execBitHandlers: GitManifestHandlersFactory = (ctx, commands) => ({
  "exec-init": () => {
    const init = ctx.runCommand(["init"]);
    assert.equal(init.status, 0, "git init should succeed for contract cards");
  },
  "exec-write-script": () => {
    ctx.writeFile("run.sh", "#!/bin/sh\necho hi\n");
  },
  "exec-config-user-name": () => {
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
  },
  "exec-config-user-email": () => {
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  "exec-enable-filemode": () => {
    const fileMode = ctx.runCommand(["config", "core.filemode", "true"]);
    assert.equal(fileMode.status, 0, "core.filemode should be enabled for the contract card repo");
  },
  "exec-stage-script": () => {
    const add = ctx.runCommand(["add", "run.sh"]);
    assert.equal(add.status, 0, "the executable file should be staged");
  },
  "exec-set-index-mode": () => {
    const chmod = ctx.runCommand(["update-index", "--chmod=+x", "run.sh"]);
    assert.equal(chmod.status, 0, "the executable mode should be applied to the index entry");
  },
  "exec-commit-script": () => {
    const commit = ctx.runCommand(["commit", "-m", "exec-bit"]);
    assert.equal(commit.status, 0, "the executable file should be committed");
  },
  "exec-command-tree": () => {
    const lsTree = ctx.runCommand(["ls-tree", "HEAD", "run.sh"]);
    commands.push(lsTree);
    assert.equal(lsTree.status, 0, "the exec-bit card should inspect the committed tree");
  },
  "exec-observe-tree-entry": () => {
    const lsTree = ctx.runCommand(["ls-tree", "HEAD", "run.sh"]);
    assert.equal(lsTree.status, 0, "ls-tree should resolve the committed entry");
    assert.ok(lsTree.stdout.includes("run.sh"), "the committed entry should be visible in the tree");
  },
});

export const phantomStatusHandlers: GitManifestHandlersFactory = (ctx, commands) => {
  const lf = "alpha\nbeta\ngamma\ndelta\n";

  return {
    "phantom.init": () => {
      const init = ctx.runCommand(["init"]);
      assert.equal(init.status, 0, "git init should succeed for contract cards");
    },
    "phantom.write-attributes": () => {
      ctx.writeFile(".gitattributes", "* text=auto\n");
    },
    "phantom.write-phantom-baseline": () => {
      ctx.writeFile("phantom.txt", lf);
    },
    "phantom.write-real-baseline": () => {
      ctx.writeFile("real.txt", lf);
    },
    "phantom.config-user-name": () => {
      const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
      assert.equal(userName.status, 0, "user.name should be configured");
    },
    "phantom.config-user-email": () => {
      const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
      assert.equal(userEmail.status, 0, "user.email should be configured");
    },
    "phantom.add-baseline": () => {
      const add = ctx.runCommand(["add", "."]);
      assert.equal(add.status, 0, "the initial files should be staged");
    },
    "phantom.commit-base": () => {
      const commit = ctx.runCommand(["commit", "-m", "base"]);
      assert.equal(commit.status, 0, "the baseline commit should succeed");
    },
    "phantom.write-phantom-crlf": () => {
      const crlf = lf.replace(/\n/g, "\r\n");
      fs.writeFileSync(path.join(ctx.repoRoot, "phantom.txt"), crlf);
    },
    "phantom.stage-crlf": () => {
      const stage = ctx.runCommand(["add", "phantom.txt"]);
      assert.equal(stage.status, 0, "the CRLF copy should be staged");
    },
    "phantom.write-phantom-lf": () => {
      fs.writeFileSync(path.join(ctx.repoRoot, "phantom.txt"), lf);
    },
    "phantom.write-real-edit": () => {
      fs.writeFileSync(path.join(ctx.repoRoot, "real.txt"), "alpha\nBETA\ngamma\ndelta\n");
    },
    "phantom.product-status": () => {
      const status = ctx.runCommand(["status", "--porcelain=v1"]);
      commands.push(status);
      assert.equal(status.status, 0, "status should run");
    },
    "phantom.observe-status": () => {
      const status = ctx.runCommand(["status", "--porcelain=v1"]);
      assert.equal(status.status, 0, "status should run");
      assert.ok(status.stdout.includes("phantom.txt"), "status should mention the phantom path");
      assert.ok(status.stdout.includes("real.txt"), "status should mention the genuine edit path");
    },
  };
};

// The submit staged-index guard names the opened files that carry a separate
// user-staged change by running `git diff --cached --name-only -z`. This pins
// the contract that guard now depends on: the command names a path whose index
// entry differs from HEAD (a genuine `git add`), and omits a worktree-only edit
// and an untracked file. Both omissions matter because the guard must let an
// ordinary opened edit and unrelated new files through while still catching a
// user's staged change.
export const stagedDiffNamesHandlers: GitManifestHandlersFactory = (ctx, commands) => ({
  "staged.init": () => {
    const init = ctx.runCommand(["init"]);
    assert.equal(init.status, 0, "git init should succeed for contract cards");
  },
  "staged.write-worktree-only-baseline": () => {
    ctx.writeFile("worktree-only.txt", "base\n");
  },
  "staged.write-staged-baseline": () => {
    ctx.writeFile("staged.txt", "base\n");
  },
  "staged.config-user-name": () => {
    const userName = ctx.runCommand(["config", "--local", "user.name", "Contract Card"]);
    assert.equal(userName.status, 0, "user.name should be configured");
  },
  "staged.config-user-email": () => {
    const userEmail = ctx.runCommand(["config", "--local", "user.email", "contract@example.com"]);
    assert.equal(userEmail.status, 0, "user.email should be configured");
  },
  "staged.add-baseline": () => {
    const add = ctx.runCommand(["add", "worktree-only.txt", "staged.txt"]);
    assert.equal(add.status, 0, "the baseline files should be staged");
  },
  "staged.commit-baseline": () => {
    const commit = ctx.runCommand(["commit", "-m", "baseline"]);
    assert.equal(commit.status, 0, "the baseline commit should succeed");
  },
  "staged.write-worktree-only-edit": () => {
    // A worktree-only edit: changed on disk but never staged into the index.
    ctx.writeFile("worktree-only.txt", "worktree edit\n");
  },
  "staged.write-staged-edit": () => {
    // A genuine staged change: the index entry now differs from HEAD.
    ctx.writeFile("staged.txt", "staged edit\n");
  },
  "staged.add-index-change": () => {
    const stage = ctx.runCommand(["add", "staged.txt"]);
    assert.equal(stage.status, 0, "the staged change should enter the index");
  },
  "staged.write-untracked": () => {
    // An untracked file: present on disk, absent from both index and HEAD.
    ctx.writeFile("untracked.txt", "new\n");
  },
  "staged.product-diff-names": () => {
    const diff = ctx.runCommand([
      "diff",
      "--cached",
      "--name-only",
      "-z",
      "--no-renames",
      "--ignore-submodules=all",
    ]);
    commands.push(diff);
    assert.equal(diff.status, 0, "diff --cached --name-only should run");
  },
  "staged.observe-diff-names": () => {
    const diff = ctx.runCommand([
      "diff",
      "--cached",
      "--name-only",
      "-z",
      "--no-renames",
      "--ignore-submodules=all",
    ]);
    assert.equal(diff.status, 0, "diff --cached --name-only should run");
    const names = diff.stdout.split("\0").filter((p) => p.length > 0);
    assert.deepEqual(
      names,
      ["staged.txt"],
      `diff --cached --name-only should name only the staged path, saw: ${names.join(",")}`,
    );
  },
});
