import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import { fs } from "../../src/platform/hostFs.js";
import os from "node:os";
import path from "node:path";
import { TestRepo, normalize } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";

function mkRoot(): string {
  return fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "soda-sidequest-submit-refresh-")));
}

function readSidequestRegistryEntry(r: TestRepo, name: string): { baseSha: string; path: string; state: string } {
  const registryPath = path.join(r.home, ".sd", "sidequests.json");
  const registry = /* SAFETY: asserted as { sidequests: Record<string, { baseSha: string; path: string; state: string }>; }. */ JSON.parse(fs.readFileSync(registryPath, "utf8")) as {
    sidequests: Record<string, { baseSha: string; path: string; state: string }>;
  };
  return registry.sidequests[name];
}

function parseEnvelope(output: string): { data: Array<JsonObject> } {
  return /* SAFETY: asserted as { data: Array<JsonObject> }. */ JSON.parse(output) as { data: Array<JsonObject> };
}

function describeOutput(output: string, repo: TestRepo): string {
  return normalize(output, { cwd: repo.cwd, home: repo.home });
}

function collectEqualFailure<TUnparsed, TUnparsed1>(actual: TUnparsed, expected: TUnparsed1, message: string, errors: string[]): void {
  if (actual !== expected) {
    errors.push(`${message}\n+ actual - expected\n+ '${String(actual)}'\n- '${String(expected)}'`);
  }
}

async function createConflictedRefreshFixture(): Promise<{
  repo: TestRepo;
  root: string;
  sqPath: string;
  originTip: string;
}> {
  const repo = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
  const root = mkRoot();

  const start = await repo.runSd(["sidequest", "start", "feat", "-r", root]);
  assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
  const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

  fs.writeFileSync(path.join(sqPath, "app.txt"), "sidequest\n");
  assert.equal((await repo.runSdIn(sqPath, ["submit", "-d", "sidequest edit"])).status, 0, "sidequest submit failed");

  fs.writeFileSync(path.join(repo.cwd, "app.txt"), "origin\n");
  assert.equal((await repo.runSd(["submit", "-d", "origin edit"])).status, 0, "origin submit failed");

  const originTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();

  const refresh = await repo.runSd(["sidequest", "refresh", "feat"]);
  assert.equal(refresh.status, 0, `refresh failed: ${refresh.stderr || refresh.stdout}`);
  const refreshed = /* SAFETY: asserted as { status?: string; conflicts?: Array<{ path?: string }> }. */ parseEnvelope(refresh.stdout).data[0] as { status?: string; conflicts?: Array<{ path?: string }> };
  assert.equal(refreshed.status, "conflicted", "the refresh enters a conflicted state");
  assert.deepEqual(refreshed.conflicts, [{ path: "app.txt" }], "the conflicting path is reported");

  const resolve = await repo.runSdIn(sqPath, ["resolve", "app.txt", "-u"]);
  assert.equal(resolve.status, 0, `resolve failed: ${resolve.stderr || resolve.stdout}`);

  return { repo, root, sqPath, originTip };
}

async function createNoConflictRefreshFixture(): Promise<{
  repo: TestRepo;
  root: string;
  sqPath: string;
  originTip: string;
}> {
  const repo = new TestRepo({ seed: [["app.txt", "base\n", "c1"]] });
  const root = mkRoot();

  const start = await repo.runSd(["sidequest", "start", "feat", "-r", root]);
  assert.equal(start.status, 0, `start failed: ${start.stderr || start.stdout}`);
  const sqPath = (/* SAFETY: asserted as { data: Array<{ path?: string }> }. */ JSON.parse(start.stdout) as { data: Array<{ path?: string }> }).data[0].path!;

  fs.writeFileSync(path.join(sqPath, "side.txt"), "side\n");
  assert.equal((await repo.runSdIn(sqPath, ["submit", "-d", "sidequest edit"])).status, 0, "sidequest submit failed");

  fs.writeFileSync(path.join(repo.cwd, "origin.txt"), "origin\n");
  assert.equal((await repo.runSd(["submit", "-d", "origin edit"])).status, 0, "origin submit failed");

  const originTip = repo.runGit(["rev-parse", "HEAD"]).stdout.trim();

  const refresh = await repo.runSd(["sidequest", "refresh", "feat"]);
  assert.equal(refresh.status, 0, `refresh failed: ${refresh.stderr || refresh.stdout}`);
  const refreshed = /* SAFETY: asserted as { status?: string }. */ parseEnvelope(refresh.stdout).data[0] as { status?: string };
  assert.equal(refreshed.status, "refreshed", "the refresh completes cleanly");

  return { repo, root, sqPath, originTip };
}

describe("sd sidequest submit refresh completion", () => {
  it("sd submit lands a resolved sidequest refresh and records the refreshed baseSha", async () => {
    const fixture = await createConflictedRefreshFixture();
    try {
      const landed = await fixture.repo.runSdIn(fixture.sqPath, ["submit", "-d", "resolved refresh"]);
      assert.equal(landed.status, 0, `submit failed: ${landed.stderr || landed.stdout}`);

      const entry = readSidequestRegistryEntry(fixture.repo, "feat");
      const finishDryRun = await fixture.repo.runSd(["sidequest", "finish", "feat", "-n"]);
      assert.equal(finishDryRun.status, 0, `finish dry-run failed: ${finishDryRun.stderr || finishDryRun.stdout}`);
      const plan = /* SAFETY: asserted as { stale?: boolean }. */ parseEnvelope(finishDryRun.stdout).data[0] as { stale?: boolean };

      const errors: string[] = [];
      collectEqualFailure(
        entry.baseSha,
        fixture.originTip,
        "An assertion failure comparing the global sidequest registry baseSha to the fixture origin tip sha: the expected value is the origin tip sha captured after the conflicting origin commit, and the received value is the pre-refresh baseSha recorded when the sidequest was started.",
        errors,
      );
      collectEqualFailure(
        plan.stale,
        false,
        `An assertion failure comparing sd sidequest finish -n data.stale to false: the expected value is false, and the received value is true. Output: ${describeOutput(finishDryRun.stdout, fixture.repo)}`,
        errors,
      );
      assert.equal(errors.length, 0, errors.join("\n\n"));
    } finally {
      fixture.repo.destroy();
      fs.rmSync(fixture.root, { recursive: true, force: true });
    }
  });

  it("sd continue lands a resolved sidequest refresh and records the refreshed baseSha", async () => {
    const fixture = await createConflictedRefreshFixture();
    try {
      const continued = await fixture.repo.runSdIn(fixture.sqPath, ["continue"]);
      assert.equal(continued.status, 0, `continue failed: ${continued.stderr || continued.stdout}`);

      const entry = readSidequestRegistryEntry(fixture.repo, "feat");
      assert.equal(entry.baseSha, fixture.originTip, "the continue-side refreshed baseSha matches the captured origin tip");

      const finishDryRun = await fixture.repo.runSd(["sidequest", "finish", "feat", "-n"]);
      assert.equal(finishDryRun.status, 0, `finish dry-run failed: ${finishDryRun.stderr || finishDryRun.stdout}`);
      const plan = /* SAFETY: asserted as { stale?: boolean }. */ parseEnvelope(finishDryRun.stdout).data[0] as { stale?: boolean };
      assert.equal(plan.stale, false, `the continue-side dry-run reports stale false: ${describeOutput(finishDryRun.stdout, fixture.repo)}`);
    } finally {
      fixture.repo.destroy();
      fs.rmSync(fixture.root, { recursive: true, force: true });
    }
  });

  it("a non-conflicting refresh lands and records the refreshed baseSha", async () => {
    const fixture = await createNoConflictRefreshFixture();
    try {
      const entry = readSidequestRegistryEntry(fixture.repo, "feat");
      assert.equal(entry.baseSha, fixture.originTip, "the non-conflicting refresh baseSha matches the captured origin tip");

      const finishDryRun = await fixture.repo.runSd(["sidequest", "finish", "feat", "-n"]);
      assert.equal(finishDryRun.status, 0, `finish dry-run failed: ${finishDryRun.stderr || finishDryRun.stdout}`);
      const plan = /* SAFETY: asserted as { stale?: boolean }. */ parseEnvelope(finishDryRun.stdout).data[0] as { stale?: boolean };
      assert.equal(plan.stale, false, `the non-conflicting dry-run reports stale false: ${describeOutput(finishDryRun.stdout, fixture.repo)}`);
    } finally {
      fixture.repo.destroy();
      fs.rmSync(fixture.root, { recursive: true, force: true });
    }
  });
});
