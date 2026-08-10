// AUDIT KEEP_REAL_GIT: real hook file capture of pre-commit/reference-transaction/pre-push
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { fs } from "../../../src/platform/hostFs.js";
import { buildGitInterlockProvenanceRecord, readInterlockMeta, writeInterlockMeta } from "../../../src/git/interlockMeta.js";
import { gitInterlockHooksDir, repoWorkspaceDir } from "../../../src/workspace/paths.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

function combineOutput(result: { stdout: string | Buffer; stderr: string }): string {
  const stdout = typeof result.stdout === "string" ? result.stdout : result.stdout.toString("utf8");
  return `${stdout}\n${result.stderr}`.trim();
}

function writeHook(hooksDir: string, hookName: string, body: string): void {
  const hookPath = path.join(hooksDir, hookName);
  fs.writeFileSync(hookPath, body, "utf8");
  fs.chmodSync(hookPath, 0o755);
}

async function createIntegratedRepoWithHooks(): Promise<{
  r: RealSdRepo;
  managedHooksDir: string;
  preCommitBody: string;
  referenceTransactionBody: string;
  prePushBody: string;
  postMergeBody: string;
  postCheckoutBody: string;
}> {
  const r = new RealSdRepo();
  try {
    r.commit("README.md", "base\n", "initial");

    const init = await r.runSd(["init"]);
    assert.equal(init.status, 0, combineOutput(init));

    const workspaceDir = repoWorkspaceDir(r.cwd);
    const managedHooksDir = gitInterlockHooksDir(workspaceDir);
    const interlockRecord = buildGitInterlockProvenanceRecord({
      repoRoot: r.cwd,
      priorHooksPath: ".git/hooks",
      scope: "repo",
      generation: 1,
      capturedAt: new Date().toISOString(),
      currentConfig: "",
    });
    writeInterlockMeta(workspaceDir, interlockRecord, "");

    const interlockMeta = readInterlockMeta(workspaceDir);
    if (!interlockMeta) {
      throw new Error("expected interlock metadata after sd init");
    }

    const ownHooksDir = interlockMeta.resolvedHooksPath;

    const preCommitBody = "repo pre-commit hook body\n";
    const referenceTransactionBody = "repo reference-transaction hook body\n";
    const prePushBody = "repo pre-push hook body\n";
    const postMergeBody = "repo post-merge hook body\n";
    const postCheckoutBody = "repo post-checkout hook body\n";

    writeHook(ownHooksDir, "pre-commit", preCommitBody);
    writeHook(ownHooksDir, "reference-transaction", referenceTransactionBody);
    writeHook(ownHooksDir, "pre-push", prePushBody);
    writeHook(ownHooksDir, "post-merge", postMergeBody);
    writeHook(ownHooksDir, "post-checkout", postCheckoutBody);

    const status = await r.runSd(["status"]);
    assert.equal(status.status, 0, combineOutput(status));

    return {
      r,
      managedHooksDir,
      preCommitBody,
      referenceTransactionBody,
      prePushBody,
      postMergeBody,
      postCheckoutBody,
    };
  } catch (error) {
    r.destroy();
    throw error;
  }
}

describe("lifecycle hook capture", () => {
  it("captures the repo's own post-merge and post-checkout hook bodies into the managed workspace", async () => {
    const { r, managedHooksDir, postMergeBody, postCheckoutBody } = await createIntegratedRepoWithHooks();
    try {
      const postMergeCapturedPath = path.join(managedHooksDir, "post-merge.old");
      const postCheckoutCapturedPath = path.join(managedHooksDir, "post-checkout.old");

      assert.ok(
        fs.existsSync(postMergeCapturedPath),
        "expected <workspace>/.sd/git-hooks/post-merge.old to exist and to equal the repo's own post-merge hook body",
      );
      assert.equal(
        fs.readFileSync(postMergeCapturedPath, "utf8"),
        postMergeBody,
        "expected <workspace>/.sd/git-hooks/post-merge.old to exist and to equal the repo's own post-merge hook body",
      );

      assert.ok(
        fs.existsSync(postCheckoutCapturedPath),
        "expected <workspace>/.sd/git-hooks/post-checkout.old to exist and to equal the repo's own post-checkout hook body",
      );
      assert.equal(
        fs.readFileSync(postCheckoutCapturedPath, "utf8"),
        postCheckoutBody,
        "expected <workspace>/.sd/git-hooks/post-checkout.old to exist and to equal the repo's own post-checkout hook body",
      );
    } finally {
      r.destroy();
    }
  });

  it("still captures the pre-commit, reference-transaction, and pre-push hooks", async () => {
    const { r, managedHooksDir, preCommitBody, referenceTransactionBody, prePushBody } = await createIntegratedRepoWithHooks();
    try {
      const preCommitCapturedPath = path.join(managedHooksDir, "pre-commit.old");
      const referenceTransactionCapturedPath = path.join(managedHooksDir, "reference-transaction.old");
      const prePushCapturedPath = path.join(managedHooksDir, "pre-push.old");

      assert.equal(fs.readFileSync(preCommitCapturedPath, "utf8"), preCommitBody);
      assert.equal(fs.readFileSync(referenceTransactionCapturedPath, "utf8"), referenceTransactionBody);
      assert.equal(fs.readFileSync(prePushCapturedPath, "utf8"), prePushBody);
    } finally {
      r.destroy();
    }
  });
});
