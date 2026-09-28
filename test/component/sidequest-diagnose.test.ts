import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { describe, it } from "node:test";
import { TestRepo } from "./harness.js";

describe("sd sidequest diagnose", () => {
  it("reports sidequest invariants and journal pull evidence", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-diagnose-"));
    try {
      const start = await repo.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);

      const diagnose = await repo.runSd(["sidequest", "diagnose", "feat"]);
      assert.equal(diagnose.status, 0, diagnose.stderr || diagnose.stdout);
      const data = /* SAFETY: asserted as Array<{ name: string; stream: string; state: string; worktreeExists: boolean; baseSha: string; streamTip: string; staleBase: boolean; lastPullEventId: string | null; tipHistory: Array<{ op: string; newTip: string }>; }>. */ JSON.parse(diagnose.stdout).data as Array<{
        name: string;
        stream: string;
        state: string;
        worktreeExists: boolean;
        baseSha: string;
        streamTip: string;
        staleBase: boolean;
        lastPullEventId: string | null;
        tipHistory: Array<{ op: string; newTip: string }>;
      }>;
      assert.equal(data.length, 1);
      assert.equal(data[0].name, "feat");
      assert.equal(data[0].stream, "feat");
      assert.equal(data[0].state, "active");
      assert.equal(data[0].worktreeExists, true);
      assert.match(data[0].baseSha, /^[0-9a-f]{40}$/);
      assert.match(data[0].streamTip, /^[0-9a-f]{40}$/);
      assert.equal(data[0].staleBase, false);
      assert.equal(data[0].lastPullEventId, null);
      assert.equal(data[0].tipHistory[0].op, "sidequest-start");
      assert.equal(data[0].tipHistory[0].newTip, data[0].streamTip);
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("recovers a sidequest stream and worktree to a selected tip", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-recover-"));
    try {
      const start = await repo.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      const sqPath = /* SAFETY: asserted as string. */ JSON.parse(start.stdout).data[0].path as string;
      const original = /* SAFETY: asserted as string. */ JSON.parse((await repo.runSd(["sidequest", "diagnose", "feat"])).stdout).data[0].streamTip as string;

      fs.writeFileSync(path.join(sqPath, "README.md"), "sidequest\n");
      const submit = await repo.runSdIn(sqPath, ["submit", "-d", "sidequest edit"]);
      assert.equal(submit.status, 0, submit.stderr || submit.stdout);

      const moved = /* SAFETY: asserted as string. */ JSON.parse((await repo.runSd(["sidequest", "diagnose", "feat"])).stdout).data[0].streamTip as string;
      assert.notEqual(moved, original);

      const recovered = await repo.runSd(["sidequest", "recover", "feat", "-t", original]);
      assert.equal(recovered.status, 0, recovered.stderr || recovered.stdout);

      const diagnosed = /* SAFETY: asserted as { streamTip: string; tipHistory: Array<{ op: string }> }. */ JSON.parse((await repo.runSd(["sidequest", "diagnose", "feat"])).stdout).data[0] as { streamTip: string; tipHistory: Array<{ op: string }> };
      assert.equal(diagnosed.streamTip, original);
      assert.ok(diagnosed.tipHistory.some((entry) => entry.op === "sidequest-recover"));
      assert.equal(fs.readFileSync(path.join(sqPath, "README.md"), "utf8"), "base\n");
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses recover when sidequest worktree has uncommitted changes", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-recover-dirty-"));
    try {
      const start = await repo.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      const sqPath = /* SAFETY: asserted as string. */ JSON.parse(start.stdout).data[0].path as string;
      const original = /* SAFETY: asserted as string. */ JSON.parse((await repo.runSd(["sidequest", "diagnose", "feat"])).stdout).data[0].streamTip as string;

      const dirtyPath = path.join(sqPath, "dirty.txt");
      fs.writeFileSync(dirtyPath, "dirty\n");

      const recovered = await repo.runSd(["sidequest", "recover", "feat", "-t", original]);
      assert.notEqual(recovered.status, 0, recovered.stderr || recovered.stdout);
      const err = JSON.parse(recovered.stdout);
      assert.match(err.error, /sidequest feat has uncommitted changes\./);
      assert.match(err.hint, /Submit or revert them inside the sidequest first\./);

      assert.equal(fs.readFileSync(dirtyPath, "utf8"), "dirty\n");
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses recover and refresh with index-only staged content and preserves its blob", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-index-only-"));
    try {
      const start = await repo.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      const sqPath = /* SAFETY: asserted as string. */ JSON.parse(start.stdout).data[0].path as string;
      const original = /* SAFETY: asserted as string. */ JSON.parse((await repo.runSd(["sidequest", "diagnose", "feat"])).stdout).data[0].streamTip as string;

      const stagedPath = path.join(sqPath, "index-only.txt");
      fs.writeFileSync(stagedPath, "staged\n");
      const staged = repo.runGitIn(sqPath, ["add", "index-only.txt"]);
      assert.equal(staged.status, 0, staged.stderr || staged.stdout);
      fs.rmSync(stagedPath);
      const blob = repo.runGitIn(sqPath, ["rev-parse", ":index-only.txt"]);
      assert.equal(blob.status, 0, blob.stderr || blob.stdout);
      const stagedBlob = blob.stdout.trim();
      assert.match(stagedBlob, /^[0-9a-f]{40}$/);
      assert.equal(fs.existsSync(stagedPath), false);

      repo.externalCommit("upstream.txt", "upstream\n", "advance base");
      const registryPath = path.join(repo.home, ".sd", "sidequests.json");
      const registry = JSON.parse(fs.readFileSync(registryPath, "utf8"));
      registry.sidequests.feat.baseSha = "0".repeat(40);
      fs.writeFileSync(registryPath, JSON.stringify(registry, null, 2) + "\n");
      const stale = /* SAFETY: asserted as { staleBase: boolean }. */ JSON.parse((await repo.runSd(["sidequest", "diagnose", "feat"])).stdout).data[0] as { staleBase: boolean };
      assert.equal(stale.staleBase, true);

      const recovered = await repo.runSd(["sidequest", "recover", "feat", "-t", original]);
      assert.notEqual(recovered.status, 0, recovered.stderr || recovered.stdout);
      const recoverErr = JSON.parse(recovered.stdout);
      assert.match(recoverErr.error, /sidequest feat has uncommitted changes\./);
      assert.match(recoverErr.hint, /Submit or revert them inside the sidequest first\./);
      assert.equal(repo.runGitIn(sqPath, ["rev-parse", ":index-only.txt"]).stdout.trim(), stagedBlob);
      assert.equal(fs.existsSync(stagedPath), false);
      assert.equal(/* SAFETY: asserted as string. */ JSON.parse((await repo.runSd(["sidequest", "diagnose", "feat"])).stdout).data[0].streamTip, original);

      const refreshed = await repo.runSd(["sidequest", "refresh", "feat"]);
      assert.notEqual(refreshed.status, 0, refreshed.stderr || refreshed.stdout);
      const refreshErr = JSON.parse(refreshed.stdout);
      assert.match(refreshErr.error, /sidequest feat has uncommitted changes\./);
      assert.match(refreshErr.hint, /Submit or revert them inside the sidequest first\./);
      assert.equal(repo.runGitIn(sqPath, ["rev-parse", ":index-only.txt"]).stdout.trim(), stagedBlob);
      assert.equal(fs.existsSync(stagedPath), false);
      assert.equal(/* SAFETY: asserted as string. */ JSON.parse((await repo.runSd(["sidequest", "diagnose", "feat"])).stdout).data[0].streamTip, original);
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("refuses finish when sidequest base metadata is stale", async () => {
    const repo = new TestRepo({ seed: [["README.md", "base\n", "seed"]] });
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "soda-sq-stale-"));
    try {
      const start = await repo.runSd(["sidequest", "start", "feat", "-r", root]);
      assert.equal(start.status, 0, start.stderr || start.stdout);
      const registryPath = path.join(repo.home, ".sd", "sidequests.json");
      const registry = JSON.parse(fs.readFileSync(registryPath, "utf8"));
      registry.sidequests.feat.baseSha = "0".repeat(40);
      fs.writeFileSync(registryPath, JSON.stringify(registry, null, 2) + "\n");

      const finish = await repo.runSd(["sidequest", "finish", "feat"]);
      assert.notEqual(finish.status, 0);
      const err = JSON.parse(finish.stdout);
      assert.match(err.error, /must be refreshed/);
      assert.match(err.hint, /sidequest refresh feat/);
    } finally {
      repo.destroy();
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});
