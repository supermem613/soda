// AUDIT KEEP_REAL_GIT: real managed hook set pin + post-merge/post-checkout body capture
import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";

import { inspectGitInterlock } from "../../../src/git/interlock.js";
import { buildGitInterlockProvenanceRecord, readInterlockMeta, writeInterlockMeta } from "../../../src/git/interlockMeta.js";
import { fs } from "../../../src/platform/hostFs.js";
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

describe("managed lifecycle hook set", () => {
  it("keeps the managed hook set pinned to the three guard hooks while capturing post-merge and post-checkout bodies", async () => {
    const { r, managedHooksDir, postMergeBody, postCheckoutBody } = await createIntegratedRepoWithHooks();
    try {
      const inspection = inspectGitInterlock(r.cwd);
      const expectedManagedHooks = ["pre-commit", "reference-transaction", "pre-push"] as const;
      const managedHookNames = inspection.hooks.map((hook) => hook.name);
      const managedDispatchers = inspection.hooks.filter((hook) => hook.exists).map((hook) => hook.name);

      assert.deepEqual(
        managedHookNames,
        expectedManagedHooks,
        "the managed hook set should stay pinned to the three guard hooks",
      );
      assert.deepEqual(
        managedDispatchers,
        expectedManagedHooks,
        "the managed hooks directory should hold dispatcher files for exactly the three guard hooks",
      );

      const postMergeCapturedPath = path.join(managedHooksDir, "post-merge.old");
      const postCheckoutCapturedPath = path.join(managedHooksDir, "post-checkout.old");

      assert.ok(
        fs.existsSync(postMergeCapturedPath),
        "expected the repo's own post-merge body to be captured as post-merge.old in the managed hooks directory",
      );
      assert.equal(
        fs.readFileSync(postMergeCapturedPath, "utf8"),
        postMergeBody,
        "expected the repo's own post-merge body to be captured as post-merge.old",
      );

      assert.ok(
        fs.existsSync(postCheckoutCapturedPath),
        "expected the repo's own post-checkout body to be captured as post-checkout.old in the managed hooks directory",
      );
      assert.equal(
        fs.readFileSync(postCheckoutCapturedPath, "utf8"),
        postCheckoutBody,
        "expected the repo's own post-checkout body to be captured as post-checkout.old",
      );
      const managedHookDispatchersOnDisk = fs
        .readdirSync(managedHooksDir)
        .filter((entry) => !entry.endsWith(".old"))
        .sort();
      assert.deepEqual(
        managedHookDispatchersOnDisk,
        ["pre-commit", "pre-push", "reference-transaction"],
        "the managed hooks directory should hold exactly the three guard hook dispatchers on disk",
      );
    } finally {
      r.destroy();
    }
  });
});
