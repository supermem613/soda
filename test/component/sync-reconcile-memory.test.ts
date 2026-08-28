import { describe, it } from "node:test";
import { strict as assert } from "node:assert";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { TestRepo } from "./harness.js";
import type { JsonObject } from "../../src/domain/json.js";

function assertOkEnvelope(out: { status: number; stdout: string; stderr: string }, command: string): JsonObject {
  assert.equal(out.status, 0, `${command} failed: ${out.stderr || out.stdout}`);
  const parsed = /* SAFETY: asserted as { ok?: boolean; command?: string; data?: unknown }. */ JSON.parse(out.stdout) as { ok?: boolean; command?: string; data?: unknown };
  assert.equal(parsed.ok, true, `${command} returned an error envelope: ${out.stdout}`);
  assert.equal(parsed.command, command, `${command} returned unexpected command: ${out.stdout}`);
  return /* SAFETY: asserted as JsonObject. */ parsed as JsonObject;
}

function assertGitOk(result: { status: number; stdout: string; stderr: string }, context: string): void {
  assert.equal(result.status, 0, `${context}\n${result.stderr || result.stdout}`);
}

function makeSeedFiles(files: Array<[string, string]>): Array<[string, string, string]> {
  return files.map(([rel, content], index) => [rel, content, `seed ${index + 1}`]);
}

async function makeRemoteWorld(seedFiles: Array<[string, string]>) {
  const tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "soda-sync-two-way-"));
  const remoteDir = path.join(tempRoot, "remote.git");
  const source = new TestRepo({ seed: makeSeedFiles(seedFiles) });
  const scratch = new TestRepo();

  try {
    assertGitOk(source.runGit(["init", "--bare", "-b", "main", remoteDir]), `init bare remote ${remoteDir}`);
    source.setGitConfig("user.email", "seed@t");
    source.setGitConfig("user.name", "seed");
    const initOut = await source.runSd(["init"]);
    assertOkEnvelope(initOut, "init");
    const connectOut = await source.runSd(["connect", remoteDir]);
    assertOkEnvelope(connectOut, "connect");
    assertGitOk(source.runGit(["push", "-q", "origin", "main"]), "push seed repo to remote");

    return { tempRoot, remoteDir, source, scratch };
  } catch (error) {
    source.destroy();
    scratch.destroy();
    fs.rmSync(tempRoot, { recursive: true, force: true });
    throw error;
  }
}

async function cloneFromRemote(harness: TestRepo, remoteDir: string, cloneDir: string) {
  const cloneHarness = new TestRepo();
  const cloneOut = await cloneHarness.runSd(["clone", remoteDir, cloneDir]);
  assertOkEnvelope(cloneOut, "clone");
  return { repo: cloneHarness, dir: cloneDir };
}

function readFileAt(cwd: string, rel: string): string {
  return fs.readFileSync(path.join(cwd, rel), "utf8");
}

function writeFileAt(cwd: string, rel: string, content: string): void {
  const fullPath = path.join(cwd, rel);
  fs.mkdirSync(path.dirname(fullPath), { recursive: true });
  fs.writeFileSync(fullPath, content);
}

function commitFile(repo: TestRepo, cwd: string, rel: string, content: string, message: string): void {
  writeFileAt(cwd, rel, content);
  assertGitOk(repo.runGitIn(cwd, ["add", rel]), `add ${rel}`);
  assertGitOk(repo.runGitIn(cwd, ["commit", "-qm", message]), `commit ${message}`);
}

describe("sync reconcile memory", () => {
  it("reconciles divergent append-only edits without loss", async () => {
    const world = await makeRemoteWorld([["log.jsonl", "l0\n"]]);
    const cloneADir = path.join(world.tempRoot, "clone-a");
    const cloneBDir = path.join(world.tempRoot, "clone-b");
    const cloneA = await cloneFromRemote(world.scratch, world.remoteDir, cloneADir);
    const cloneB = await cloneFromRemote(world.scratch, world.remoteDir, cloneBDir);
    try {
      cloneA.repo.runGitIn(cloneA.dir, ["config", "user.email", "a@t"]);
      cloneA.repo.runGitIn(cloneA.dir, ["config", "user.name", "a"]);
      cloneB.repo.runGitIn(cloneB.dir, ["config", "user.email", "b@t"]);
      cloneB.repo.runGitIn(cloneB.dir, ["config", "user.name", "b"]);

      commitFile(cloneA.repo, cloneA.dir, "log.jsonl", "l0\nlA\n", "append A");
      const aSync = await cloneA.repo.runSdIn(cloneA.dir, ["sync"]);
      assertOkEnvelope(aSync, "sync");

      commitFile(cloneB.repo, cloneB.dir, "log.jsonl", "l0\nlB\n", "append B");
      const bSync = await cloneB.repo.runSdIn(cloneB.dir, ["sync"]);
      const bEnvelope = assertOkEnvelope(bSync, "sync");
      const data = /* SAFETY: asserted as Array<JsonObject> | undefined. */ bEnvelope.data as Array<JsonObject> | undefined;
      assert.ok(Array.isArray(data), "expected sync data envelope");
      assert.equal(data?.[0]?.status, "reconciled");
      assert.ok(Number(data?.[0]?.unioned ?? 0) >= 1, "expected divergent append union");

      const mergedLog = readFileAt(cloneB.dir, "log.jsonl");
      assert.match(mergedLog, /lA/);
      assert.match(mergedLog, /lB/);
      assert.match(mergedLog, /^l0/);
    } finally {
      cloneA.repo.destroy();
      cloneB.repo.destroy();
      world.source.destroy();
      world.scratch.destroy();
      fs.rmSync(world.tempRoot, { recursive: true, force: true });
    }
  });

  it("records a true same-path sync conflict, then continues by publishing the resolved merge", async () => {
    const world = await makeRemoteWorld([["log.jsonl", "shared\n"]]);
    const cloneADir = path.join(world.tempRoot, "clone-a");
    const cloneBDir = path.join(world.tempRoot, "clone-b");
    const cloneA = await cloneFromRemote(world.scratch, world.remoteDir, cloneADir);
    const cloneB = await cloneFromRemote(world.scratch, world.remoteDir, cloneBDir);
    try {
      cloneA.repo.runGitIn(cloneA.dir, ["config", "user.email", "a@t"]);
      cloneA.repo.runGitIn(cloneA.dir, ["config", "user.name", "a"]);
      cloneB.repo.runGitIn(cloneB.dir, ["config", "user.email", "b@t"]);
      cloneB.repo.runGitIn(cloneB.dir, ["config", "user.name", "b"]);

      writeFileAt(cloneA.dir, "log.jsonl", "A-edit\n");
      assertGitOk(cloneA.repo.runGitIn(cloneA.dir, ["add", "log.jsonl"]), "add A log");
      assertGitOk(cloneA.repo.runGitIn(cloneA.dir, ["commit", "-qm", "a edit"]), "commit A edit");
      const aSync = await cloneA.repo.runSdIn(cloneA.dir, ["sync"]);
      assertOkEnvelope(aSync, "sync");

      writeFileAt(cloneB.dir, "log.jsonl", "B-edit\n");
      assertGitOk(cloneB.repo.runGitIn(cloneB.dir, ["add", "log.jsonl"]), "add B log");
      assertGitOk(cloneB.repo.runGitIn(cloneB.dir, ["commit", "-qm", "b edit"]), "commit B edit");
      const bSync = await cloneB.repo.runSdIn(cloneB.dir, ["sync"]);
      const bEnvelope = assertOkEnvelope(bSync, "sync");
      const bData = (/* SAFETY: asserted as Array<JsonObject> | undefined. */ bEnvelope.data as Array<JsonObject> | undefined)?.[0];
      assert.equal(bData?.status, "conflicted");
      assert.equal(bData?.conflicts, 1);
      assert.match(JSON.stringify(bEnvelope), /log\.jsonl/);

      const conflicts = assertOkEnvelope(await cloneB.repo.runSdIn(cloneB.dir, ["conflicts"]), "conflicts");
      const conflictsData = /* SAFETY: asserted as Array<JsonObject> | undefined. */ conflicts.data as Array<JsonObject> | undefined;
      assert.equal(conflictsData?.length, 1, "one conflict record is available through sd conflicts");
      assert.equal(conflictsData?.[0]?.path, "log.jsonl");

      assert.match(readFileAt(cloneB.dir, "log.jsonl"), /A-edit/, "incoming side is preserved in conflict markers");
      assert.match(readFileAt(cloneB.dir, "log.jsonl"), /B-edit/, "current side is preserved in conflict markers");

      const resolved = await cloneB.repo.runSdIn(cloneB.dir, ["resolve", "log.jsonl", "-i"]);
      assertOkEnvelope(resolved, "resolve");
      assert.equal(readFileAt(cloneB.dir, "log.jsonl"), "A-edit\n");

      const continued = assertOkEnvelope(await cloneB.repo.runSdIn(cloneB.dir, ["continue"]), "continue");
      const continuedData = (/* SAFETY: asserted as Array<JsonObject> | undefined. */ continued.data as Array<JsonObject> | undefined)?.[0];
      assert.equal(continuedData?.status, "synced");
      assert.equal(continuedData?.pushed, true);
      assert.equal(readFileAt(cloneB.dir, "log.jsonl"), "A-edit\n");
    } finally {
      cloneA.repo.destroy();
      cloneB.repo.destroy();
      world.source.destroy();
      world.scratch.destroy();
      fs.rmSync(world.tempRoot, { recursive: true, force: true });
    }
  });

  it("records a true same-path pull conflict, then continues locally without publishing", async () => {
    const world = await makeRemoteWorld([["log.jsonl", "shared\n"]]);
    const cloneADir = path.join(world.tempRoot, "clone-a");
    const cloneBDir = path.join(world.tempRoot, "clone-b");
    const cloneA = await cloneFromRemote(world.scratch, world.remoteDir, cloneADir);
    const cloneB = await cloneFromRemote(world.scratch, world.remoteDir, cloneBDir);
    try {
      cloneA.repo.runGitIn(cloneA.dir, ["config", "user.email", "a@t"]);
      cloneA.repo.runGitIn(cloneA.dir, ["config", "user.name", "a"]);
      cloneB.repo.runGitIn(cloneB.dir, ["config", "user.email", "b@t"]);
      cloneB.repo.runGitIn(cloneB.dir, ["config", "user.name", "b"]);

      writeFileAt(cloneA.dir, "log.jsonl", "A-edit\n");
      assertGitOk(cloneA.repo.runGitIn(cloneA.dir, ["add", "log.jsonl"]), "add A log");
      assertGitOk(cloneA.repo.runGitIn(cloneA.dir, ["commit", "-qm", "a edit"]), "commit A edit");
      assertOkEnvelope(await cloneA.repo.runSdIn(cloneA.dir, ["sync"]), "sync");

      writeFileAt(cloneB.dir, "log.jsonl", "B-edit\n");
      assertGitOk(cloneB.repo.runGitIn(cloneB.dir, ["add", "log.jsonl"]), "add B log");
      assertGitOk(cloneB.repo.runGitIn(cloneB.dir, ["commit", "-qm", "b edit"]), "commit B edit");
      const pull = assertOkEnvelope(await cloneB.repo.runSdIn(cloneB.dir, ["pull"]), "pull");
      const pullData = (/* SAFETY: asserted as Array<JsonObject> | undefined. */ pull.data as Array<JsonObject> | undefined)?.[0];
      assert.equal(pullData?.status, "conflicted");
      assert.equal(pullData?.conflicts, 1);

      const conflicts = assertOkEnvelope(await cloneB.repo.runSdIn(cloneB.dir, ["conflicts"]), "conflicts");
      const conflictsData = /* SAFETY: asserted as Array<JsonObject> | undefined. */ conflicts.data as Array<JsonObject> | undefined;
      assert.equal(conflictsData?.[0]?.path, "log.jsonl");

      const resolved = await cloneB.repo.runSdIn(cloneB.dir, ["resolve", "log.jsonl", "-u"]);
      assertOkEnvelope(resolved, "resolve");
      assert.equal(readFileAt(cloneB.dir, "log.jsonl"), "B-edit\n");

      const continued = assertOkEnvelope(await cloneB.repo.runSdIn(cloneB.dir, ["continue"]), "continue");
      const continuedData = (/* SAFETY: asserted as Array<JsonObject> | undefined. */ continued.data as Array<JsonObject> | undefined)?.[0];
      assert.equal(continuedData?.status, "merged");
      assert.equal(continuedData?.target, "refs/heads/main");
      assert.equal(readFileAt(cloneB.dir, "log.jsonl"), "B-edit\n");
    } finally {
      cloneA.repo.destroy();
      cloneB.repo.destroy();
      world.source.destroy();
      world.scratch.destroy();
      fs.rmSync(world.tempRoot, { recursive: true, force: true });
    }
  });

  it("auto-merges a clean same-path package-lock pull without opening unrelated local files", async () => {
    const baseLock = '{"packages":{}}\n';
    const localLock = '{"packages":{"local": {"version":"1.0.0"}}}\n';
    const remoteLock = '{"packages":{"remote": {"version":"2.0.0"}}}\n';
    const world = await makeRemoteWorld([["package-lock.json", baseLock]]);
    const cloneADir = path.join(world.tempRoot, "clone-a");
    const cloneBDir = path.join(world.tempRoot, "clone-b");
    const cloneA = await cloneFromRemote(world.scratch, world.remoteDir, cloneADir);
    const cloneB = await cloneFromRemote(world.scratch, world.remoteDir, cloneBDir);
    try {
      cloneA.repo.runGitIn(cloneA.dir, ["config", "user.email", "a@t"]);
      cloneA.repo.runGitIn(cloneA.dir, ["config", "user.name", "a"]);
      cloneB.repo.runGitIn(cloneB.dir, ["config", "user.email", "b@t"]);
      cloneB.repo.runGitIn(cloneB.dir, ["config", "user.name", "b"]);

      writeFileAt(cloneB.dir, "package-lock.json", localLock);
      assertGitOk(cloneB.repo.runGitIn(cloneB.dir, ["add", "package-lock.json"]), "add B lockfile");
      assertGitOk(cloneB.repo.runGitIn(cloneB.dir, ["commit", "-qm", "local lock"]), "commit B lockfile");

      writeFileAt(cloneA.dir, "package-lock.json", remoteLock);
      assertGitOk(cloneA.repo.runGitIn(cloneA.dir, ["add", "package-lock.json"]), "add A lockfile");
      assertGitOk(cloneA.repo.runGitIn(cloneA.dir, ["commit", "-qm", "remote lock"]), "commit A lockfile");
      assertOkEnvelope(await cloneA.repo.runSdIn(cloneA.dir, ["sync"]), "sync");

      const pull = assertOkEnvelope(await cloneB.repo.runSdIn(cloneB.dir, ["pull"]), "pull");
      const pullData = (/* SAFETY: asserted as Array<JsonObject> | undefined. */ pull.data as Array<JsonObject> | undefined)?.[0];
      assert.equal(pullData?.status, "conflicted");
      assert.equal(pullData?.conflicts, 1);

      const conflicts = assertOkEnvelope(await cloneB.repo.runSdIn(cloneB.dir, ["conflicts"]), "conflicts");
      const conflictData = /* SAFETY: asserted as Array<JsonObject> | undefined. */ conflicts.data as Array<JsonObject> | undefined;
      assert.equal(conflictData?.[0]?.path, "package-lock.json");
      assert.match(readFileAt(cloneB.dir, "package-lock.json"), /local/);
      assert.match(readFileAt(cloneB.dir, "package-lock.json"), /remote/);

      assertOkEnvelope(await cloneB.repo.runSdIn(cloneB.dir, ["resolve", "package-lock.json", "-u"]), "resolve");
      assert.equal(readFileAt(cloneB.dir, "package-lock.json"), localLock);

      const continued = assertOkEnvelope(await cloneB.repo.runSdIn(cloneB.dir, ["continue"]), "continue");
      const continuedData = (/* SAFETY: asserted as Array<JsonObject> | undefined. */ continued.data as Array<JsonObject> | undefined)?.[0];
      assert.equal(continuedData?.status, "merged");
    } finally {
      cloneA.repo.destroy();
      cloneB.repo.destroy();
      world.source.destroy();
      world.scratch.destroy();
      fs.rmSync(world.tempRoot, { recursive: true, force: true });
    }
  });
});
