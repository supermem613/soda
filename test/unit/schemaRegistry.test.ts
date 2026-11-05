import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { SodaError } from "../../src/errors.js";
import { assertRegisteredPersistentWriteTarget } from "../../src/workspace/schemaRegistry.js";
import {
  findPersistentStoreDescriptorForPath,
  listPersistentStoreDescriptors,
} from "../../src/workspace/persistentStores.js";
import { isRuntimeString } from "../../src/domain/runtime-type.js";

describe("persistent state registry", () => {
  it("persistent state registry rejects unregistered durable stores", () => {
    assert.throws(
      () => assertRegisteredPersistentWriteTarget([], "/tmp/unregistered-durable-store.json", {}),
      <TUnparsed>(error: TUnparsed) => {
        assert.ok(error instanceof SodaError, "expected a doctor-friendly SodaError");
        assert.match(error.sdMessage, /persistent state registry rejected unregistered durable store/i);
        assert.ok(isRuntimeString(error.hint) && /doctor/i.test(error.hint), "expected a doctor-oriented hint");
        return true;
      },
    );
  });

  it("covers every known persisted data surface with an explicit descriptor", () => {
    const descriptors = listPersistentStoreDescriptors();
    const ids = new Set(descriptors.map((descriptor) => descriptor.id));
    const expected = [
      "profile-config",
      "profile-sidequests-registry",
      "profile-sidequest-root",
      "profile-journal",
      "profile-perf-reports",
      "profile-root-lock",
      "profile-root-lock-manager",
      "profile-sidequests-registry-temp",
      "profile-vdiff-browser-profile",
      "workspace-config",
      "workspace-meta",
      "workspace-meta-temp",
      "workspace-repo-identity",
      "workspace-repo-identity-temp",
      "workspace-counter",
      "workspace-streams",
      "workspace-streams-temp",
      "workspace-resolution-cache",
      "workspace-git-hooks",
      "workspace-git-exclude",
      "workspace-root-lock",
      "workspace-root-lock-manager",
      "workspace-shelves",
      "workspace-shelves-lock",
      "workspace-shelves-lock-manager",
      "workspace-shelf-temp",
      "workspace-journal",
      "workspace-worktrees-root",
      "workspace-legacy-sidequests-marker",
      "workspace-dev-perf-toggle",
      "workspace-perf-reports",
      "workspace-vdiff-server-state",
      "workspace-vdiff-diagnostics",
      "workspace-review-sessions",
      "workspace-unsubmit-guard",
      "journal-undo-history",
      "journal-undo-history-temp",
      "journal-undo-snapshots",
      "worktree-pending",
      "worktree-pending-temp",
      "worktree-state-cache",
      "worktree-conflicts",
      "worktree-merge-transaction",
      "worktree-carry-journal",
      "worktree-carry-guard",
      "worktree-submit-atomic",
      "worktree-submit-receipt",
      "worktree-lock",
      "worktree-lock-manager",
      "worktree-scratch-index",
      "worktree-scratch-index-lock",
      "worktree-scratch-index-temp",
      "external-state-archive",
      "external-journal-archive",
      "external-pack-archive",
      "external-vdiff-html",
    ];
    assert.deepEqual([...ids].sort(), [...expected].sort());

    const repoRoot = "C:\\repo";
    const workspaceDir = path.join(repoRoot, ".sd");
    const homeDir = "C:\\Users\\marcusm";
    const ctx = { repoRoot, workspaceDir, wtName: "main", homeDir };
    const pathCases: Array<[string, string]> = [
      ["profile-perf-reports", path.join(homeDir, ".sd", "perf", "report.json")],
      ["profile-vdiff-browser-profile", path.join(homeDir, ".sd", "vdiff", "browser-profile", "Default", "Preferences")],
      ["workspace-git-exclude", path.join(repoRoot, ".git", "info", "exclude")],
      ["workspace-perf-reports", path.join(workspaceDir, "perf", "report.json")],
      ["workspace-vdiff-server-state", path.join(workspaceDir, "vdiff", "server-state.json")],
      ["workspace-vdiff-diagnostics", path.join(repoRoot, ".sd-vdiff-session.json")],
      ["workspace-vdiff-diagnostics", path.join(repoRoot, ".sd-vdiff-session.log")],
      ["workspace-unsubmit-guard", path.join(workspaceDir, "unsubmit-guard", "owner.json")],
    ];
    for (const [expectedId, candidatePath] of pathCases) {
      assert.equal(findPersistentStoreDescriptorForPath(candidatePath, ctx)?.id, expectedId, candidatePath);
    }
  });

  it("models lock and atomic residue artifacts explicitly", () => {
    const repoRoot = "C:\\repo";
    const workspaceDir = path.join(repoRoot, ".sd");
    const homeDir = "C:\\Users\\marcusm";
    const ctx = { repoRoot, workspaceDir, wtName: "main", homeDir };

    const pathCases: Array<[string, string]> = [
      ["profile-root-lock", path.join(homeDir, ".sd", ".lock")],
      ["profile-root-lock-manager", path.join(homeDir, ".sd", ".lock.lock")],
      ["profile-sidequests-registry-temp", path.join(homeDir, ".sd", "sidequests.json.tmp.123.456")],
      ["workspace-root-lock", path.join(workspaceDir, ".lock")],
      ["workspace-root-lock-manager", path.join(workspaceDir, ".lock.lock")],
      ["workspace-meta-temp", path.join(workspaceDir, "meta.json.tmp.0.0")],
      ["workspace-repo-identity-temp", path.join(workspaceDir, "repo-id.tmp.0.0")],
      ["workspace-streams-temp", path.join(workspaceDir, "streams.json.tmp.123.456")],
      ["worktree-lock", path.join(workspaceDir, "worktrees", ctx.wtName, ".lock")],
      ["worktree-lock-manager", path.join(workspaceDir, "worktrees", ctx.wtName, ".lock.lock")],
      ["worktree-scratch-index-lock", path.join(workspaceDir, "worktrees", ctx.wtName, "scratch.idx.lock")],
      ["worktree-pending-temp", path.join(workspaceDir, "worktrees", ctx.wtName, "pending.json.tmp.123.456")],
      ["worktree-scratch-index-temp", path.join(workspaceDir, "worktrees", ctx.wtName, "scratch.idx.tmp.123.456")],
      ["workspace-shelves-lock", path.join(workspaceDir, "shelves", ".lock")],
      ["workspace-shelves-lock-manager", path.join(workspaceDir, "shelves", ".lock.lock")],
      ["workspace-shelf-temp", path.join(workspaceDir, "shelves", "default.dpk.123.tmp")],
    ];

    for (const [expectedId, candidatePath] of pathCases) {
      assert.equal(
        findPersistentStoreDescriptorForPath(candidatePath, ctx)?.id,
        expectedId,
        candidatePath,
      );
    }
  });

  it("persistent store audit is clean", async () => {
    const repoRoot = path.resolve(process.cwd());
    const { auditPersistentStores } = await import("../../scripts/audit-persistent-stores.mjs");
    const payload = await auditPersistentStores({ repoRoot });

    assert.equal(payload.ok, true, JSON.stringify(payload));
  });
});
