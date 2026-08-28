import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";

import { repoWorkspaceDir, statePath } from "../../src/workspace/paths.js";
import { TestRepo } from "./harness.js";

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-recovery-")));
}

describe("sd sidequest recovery", () => {
  it("repairs a stale checkout marker left by a finished sidequest", async () => {
    const repo = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
    const root = mkRoot();
    try {
      const start = await repo.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, `sidequest start failed: ${start.stderr || start.stdout}`);
      const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

      const registryPath = path.join(repo.home, ".sd", "sidequests.json");
      const sidequestEntry = /* SAFETY: asserted as { sidequests: Record<string, { originWtName: string }>; }. */ JSON.parse(fs.readFileSync(registryPath, "utf8")) as {
        sidequests: Record<string, { originWtName: string }>;
      };
      const originWtName = sidequestEntry.sidequests.feat.originWtName;

      fs.writeFileSync(path.join(sqPath, "app.txt"), "sidequest\n", "utf8");
      assert.equal((await repo.runSdIn(sqPath, ["submit", "-d", "sidequest work"])).status, 0, "sidequest submit failed");

      const originTip = repo.runGitIn(repo.cwd, ["rev-parse", "HEAD"]).stdout.trim();
      const streamTip = repo.runGitIn(sqPath, ["rev-parse", "HEAD"]).stdout.trim();

      const workspaceDir = repoWorkspaceDir(repo.cwd);
      const stateFile = statePath(workspaceDir, originWtName);
      fs.writeFileSync(
        stateFile,
        `${JSON.stringify(
          {
            version: 1,
            lastKnownHEAD: null,
            lastReconcileAt: null,
            staleCheckout: { from: originTip, to: streamTip },
          },
          null,
          2,
        )}\n`,
        "utf8",
      );

      const updateRef = repo.runGitIn(repo.cwd, ["update-ref", "refs/heads/main", streamTip]);
      assert.equal(updateRef.status, 0, `branch update failed: ${updateRef.stderr || updateRef.stdout}`);
      const checkout = repo.runGitIn(repo.cwd, ["checkout", "main"]);
      assert.equal(checkout.status, 0, `target worktree checkout failed: ${checkout.stderr || checkout.stdout}`);
      const restore = repo.runGitIn(repo.cwd, ["checkout", "--force", originTip, "--", "app.txt"]);
      assert.equal(restore.status, 0, `origin content restore failed: ${restore.stderr || restore.stdout}`);
      assert.equal(fs.readFileSync(path.join(repo.cwd, "app.txt"), "utf8"), "base\n", "stale setup leaves the worktree at the pre-fold checkout");

      const scan = await repo.runSd(["recovery", "scan"]);
      assert.equal(scan.status, 0, `recovery scan failed: ${scan.stderr || scan.stdout}`);
      const scanData = /* SAFETY: asserted as { staleCheckouts?: Array<{ kind: string; worktree: string; from: string; to: string; action: string }>; }. */ JSON.parse(scan.stdout).data as {
        staleCheckouts?: Array<{ kind: string; worktree: string; from: string; to: string; action: string }>;
      };
      assert.ok(scanData.staleCheckouts && scanData.staleCheckouts.length > 0, "recovery scan reports a stale checkout marker");
      const marker = scanData.staleCheckouts![0];
      assert.equal(marker.kind, "stale-checkout-marker", "recovery scan labels the marker evidence");
      assert.equal(marker.worktree, originWtName, "recovery scan reports the stale checkout worktree");
      assert.equal(marker.from, originTip, "recovery scan reports the stale checkout source");
      assert.equal(marker.to, streamTip, "recovery scan reports the stale checkout target");
      assert.equal(marker.action, "run sd recovery fix", "recovery scan provides the repair action for the marker");

      const doctor = await repo.runSd(["doctor"]);
      assert.equal(doctor.status, 1, `doctor should report the stale checkout marker: ${doctor.stderr || doctor.stdout}`);
      const doctorData = /* SAFETY: asserted as Array<{ recordType?: string; name: string; ok: boolean; issueKind?: string; path?: string; detail: string; action?: string; }>. */ JSON.parse(doctor.stdout).data as Array<{
        recordType?: string;
        name: string;
        ok: boolean;
        issueKind?: string;
        path?: string;
        detail: string;
        action?: string;
      }>;
      assert.ok(
        doctorData.some((record) => record.name === "semantic-recovery" && record.issueKind === "stale-checkout-marker" && record.action === "run sd recovery fix"),
        "doctor reports actionable JSON evidence for the stale checkout marker",
      );

      const recovery = await repo.runSd(["recovery", "fix"]);
      assert.equal(recovery.status, 0, `recovery fix failed: ${recovery.stderr || recovery.stdout}`);
      const recoveryData = /* SAFETY: asserted as { op: string; worktree: string; refreshed: boolean; from: string; to: string; }. */ JSON.parse(recovery.stdout).data as {
        op: string;
        worktree: string;
        refreshed: boolean;
        from: string;
        to: string;
      };
      assert.equal(recoveryData.op, "fix", "recovery reports the repair operation");
      assert.equal(recoveryData.worktree, originWtName, "recovery reports the repaired worktree");
      assert.equal(recoveryData.refreshed, true, "recovery reports that it refreshed the stale checkout");
      assert.equal(recoveryData.from, originTip, "recovery reports the stale checkout source");
      assert.equal(recoveryData.to, streamTip, "recovery reports the fold target");

      assert.equal(repo.runGitIn(repo.cwd, ["rev-parse", "HEAD"]).stdout.trim(), streamTip, "recovery fix leaves HEAD at the fold target");
      assert.equal(fs.readFileSync(path.join(repo.cwd, "app.txt"), "utf8"), "sidequest\n", "recovery fix reparents the origin worktree to the fold target");

      const opened = await repo.runSd(["opened"]);
      assert.equal(opened.status, 0, `opened failed after recovery: ${opened.stderr || opened.stdout}`);
      const openedData = /* SAFETY: asserted as { changelists: Array<unknown> }. */ JSON.parse(opened.stdout).data as { changelists: Array<unknown> };
      assert.deepEqual(openedData.changelists, [], "recovery leaves no opened files behind");
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
