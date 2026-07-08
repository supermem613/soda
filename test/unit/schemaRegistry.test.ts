import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import path from "node:path";
import { SodaError } from "../../src/errors.js";
import { assertRegisteredPersistentWriteTarget } from "../../src/workspace/schemaRegistry.js";
import {
  findPersistentStoreDescriptorForPath,
  listPersistentStoreDescriptors,
} from "../../src/workspace/persistentStores.js";

describe("persistent state registry", () => {
  it("persistent state registry rejects unregistered durable stores", () => {
    assert.throws(
      () => assertRegisteredPersistentWriteTarget([], "/tmp/unregistered-durable-store.json", {}),
      (error: unknown) => {
        assert.ok(error instanceof SodaError, "expected a doctor-friendly SodaError");
        assert.match(error.sdMessage, /persistent state registry rejected unregistered durable store/i);
        assert.ok(typeof error.hint === "string" && /doctor/i.test(error.hint), "expected a doctor-oriented hint");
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
      "profile-vdiff-browser-profile",
      "workspace-config",
      "workspace-meta",
      "workspace-repo-identity",
      "workspace-counter",
      "workspace-streams",
      "workspace-resolution-cache",
      "workspace-git-hooks",
      "workspace-git-exclude",
      "workspace-shelves",
      "workspace-journal",
      "workspace-worktrees-root",
      "workspace-legacy-sidequests-marker",
      "workspace-dev-perf-toggle",
      "workspace-perf-reports",
      "workspace-vdiff-server-state",
      "workspace-vdiff-diagnostics",
      "journal-undo-history",
      "journal-undo-snapshots",
      "worktree-pending",
      "worktree-state-cache",
      "worktree-conflicts",
      "worktree-merge-transaction",
      "worktree-carry-journal",
      "worktree-carry-guard",
      "worktree-submit-atomic",
      "worktree-scratch-index",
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
    ];
    for (const [expectedId, candidatePath] of pathCases) {
      assert.equal(findPersistentStoreDescriptorForPath(candidatePath, ctx)?.id, expectedId, candidatePath);
    }
  });
});
