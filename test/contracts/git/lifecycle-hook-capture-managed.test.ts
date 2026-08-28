import path from "node:path";
import { strict as assert } from "node:assert";
import { describe, it } from "node:test";
import { isRuntimeString } from "../../../src/domain/runtime-type.js";

import { inspectGitInterlock } from "../../../src/git/interlock.js";
import { buildGitInterlockProvenanceRecord, readInterlockMeta, writeInterlockMeta } from "../../../src/git/interlockMeta.js";
import { fs } from "../../../src/platform/hostFs.js";
import { initializeOrAdopt } from "../../../src/workspace/initialize.js";
import { gitInterlockHooksDir, repoWorkspaceDir } from "../../../src/workspace/paths.js";
import { RealSdRepo } from "../../support/realSdRepo.js";

function combineOutput(result: { stdout: string | Buffer; stderr: string }): string {
  const stdout = isRuntimeString(result.stdout) ? result.stdout : result.stdout.toString("utf8");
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
  // Plain seed already has README.md "base\n" on main — skip init/add/commit SETUP.
  const r = new RealSdRepo({ seed: "plain" });
  try {
    // Adopt without runSd init — plain seed is already a git repo; sd init would
    // re-run git init SETUP for no contract gain.
    await initializeOrAdopt(r.cwd);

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

    // One status drives capture for every pin below.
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

describe("lifecycle hook capture and managed set", () => {
  // Capture bodies and the managed dispatcher set are one state after status.
  // Rebuilding the same integrated repo three times only paid SETUP tax.
  it("captures prior hook bodies and keeps the managed set pinned to the three guard hooks", async () => {
    const {
      r,
      managedHooksDir,
      preCommitBody,
      referenceTransactionBody,
      prePushBody,
      postMergeBody,
      postCheckoutBody,
    } = await createIntegratedRepoWithHooks();
    try {
      assert.equal(fs.readFileSync(path.join(managedHooksDir, "pre-commit.old"), "utf8"), preCommitBody);
      assert.equal(
        fs.readFileSync(path.join(managedHooksDir, "reference-transaction.old"), "utf8"),
        referenceTransactionBody,
      );
      assert.equal(fs.readFileSync(path.join(managedHooksDir, "pre-push.old"), "utf8"), prePushBody);

      const postMergeCapturedPath = path.join(managedHooksDir, "post-merge.old");
      const postCheckoutCapturedPath = path.join(managedHooksDir, "post-checkout.old");
      assert.ok(fs.existsSync(postMergeCapturedPath), "expected post-merge.old capture");
      assert.equal(fs.readFileSync(postMergeCapturedPath, "utf8"), postMergeBody);
      assert.ok(fs.existsSync(postCheckoutCapturedPath), "expected post-checkout.old capture");
      assert.equal(fs.readFileSync(postCheckoutCapturedPath, "utf8"), postCheckoutBody);

      const inspection = inspectGitInterlock(r.cwd);
      const expectedManagedHooks = ["pre-commit", "reference-transaction", "pre-push"] as const;
      assert.deepEqual(
        inspection.hooks.map((hook) => hook.name),
        expectedManagedHooks,
        "the managed hook set should stay pinned to the three guard hooks",
      );
      assert.deepEqual(
        inspection.hooks.filter((hook) => hook.exists).map((hook) => hook.name),
        expectedManagedHooks,
        "the managed hooks directory should hold dispatcher files for exactly the three guard hooks",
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
