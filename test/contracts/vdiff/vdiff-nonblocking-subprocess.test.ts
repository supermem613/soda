import { describe, it } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { VdiffContractRepo } from "./harness.js";

describe("vdiff subprocess smoke", () => {
  it("returns quickly with worker diagnostics while the detached server stays healthy", async () => {
    const repo = new VdiffContractRepo();
    const workerUrls: string[] = [];
    const workerPids: number[] = [];
    try {
      repo.commit("alpha.txt", "base\n", "seed");
      const init = repo.runSd(["init"]);
      assert.equal(init.status, 0, init.stderr || init.stdout);
      repo.writeFile("alpha.txt", "changed\n");
      const assigned = repo.runSd(["assign", "-c", "default", "alpha.txt"]);
      assert.equal(assigned.status, 0, assigned.stderr || assigned.stdout);

      const foregroundReturnBudgetMs = 12_000;
      const startedAt = Date.now();
      const first = repo.runSd(["vdiff", "--no-window"], 15_000);
      const elapsedMs = Date.now() - startedAt;

      assert.equal(first.status, 0, first.stderr || first.stdout);
      assert.ok(elapsedMs <= foregroundReturnBudgetMs, `foreground vdiff should return without waiting for the server lifecycle, took ${elapsedMs}ms`);

      const firstRecord = parseFirstRecord(first.stdout);
      workerUrls.push(firstRecord.url);
      assert.equal(firstRecord.mode, undefined);
      assert.equal(firstRecord.window, "skipped");
      assert.equal(firstRecord.recordCount, undefined);
      assert.match(firstRecord.url, /^http:\/\/127\.0\.0\.1:\d+\/\?token=[a-f0-9]+$/);
      assert.match(firstRecord.sessionId, /^vdiff-worker-\d+$/);
      assert.match(firstRecord.logPath, /\.sd-vdiff-vdiff-worker-\d+\.log$/);
      assert.match(firstRecord.sessionPath, /\.sd-vdiff-vdiff-worker-\d+\.json$/);
      assert.equal(path.dirname(firstRecord.logPath), path.join(repo.cwd, ".sd", "vdiff"));
      assert.equal(path.dirname(firstRecord.sessionPath), path.join(repo.cwd, ".sd", "vdiff"));
      const firstPid = Number(firstRecord.workerPid);
      assert.ok(firstPid > 0);
      workerPids.push(firstPid);

      assert.equal(await healthz(firstRecord.url), true);

      const second = repo.runSd(["vdiff", "--no-window"], 15_000);
      assert.equal(second.status, 0, second.stderr || second.stdout);
      const secondRecord = parseFirstRecord(second.stdout);
      workerUrls.push(secondRecord.url);
      const secondPid = Number(secondRecord.workerPid);
      assert.ok(secondPid > 0);
      workerPids.push(secondPid);
      assert.notEqual(secondRecord.url, firstRecord.url);
      assert.notEqual(secondRecord.sessionId, firstRecord.sessionId);
      assert.notEqual(secondRecord.workerPid, firstRecord.workerPid);
    } finally {
      try {
        await Promise.all(workerUrls.map((url) => shutdown(url)));
        await Promise.all(workerUrls.map((url) => waitForServerClose(url)));
        await Promise.all(workerPids.map((pid) => waitForWorkerExit(pid)));
      } finally {
        await Promise.all(workerPids.map((pid) => terminateWorkerIfRunning(pid)));
        await repo.destroy();
      }
    }
  });

  it("reaps a detached worker discovered on disk when its pid was never recorded", async () => {
    const repo = new VdiffContractRepo();
    let discoveredPid: number | undefined;
    try {
      repo.commit("alpha.txt", "base\n", "seed");
      const init = repo.runSd(["init"]);
      assert.equal(init.status, 0, init.stderr || init.stdout);
      repo.writeFile("alpha.txt", "changed\n");
      const assigned = repo.runSd(["assign", "-c", "default", "alpha.txt"]);
      assert.equal(assigned.status, 0, assigned.stderr || assigned.stdout);

      const first = repo.runSd(["vdiff", "--no-window"], 15_000);
      assert.equal(first.status, 0, first.stderr || first.stdout);

      discoveredPid = readWorkerPidFromDisk(repo.cwd);
      assert.ok(discoveredPid > 0);

      const firstRecord = parseFirstRecord(first.stdout);
      assert.equal(await healthz(firstRecord.url), true);

      let destroyError: unknown;
      try {
        await repo.destroy();
      } catch (err) {
        destroyError = err;
      }

      assert.equal(destroyError, undefined, `expected destroy not to throw, got ${String(destroyError)}`);
      await waitForWorkerExit(discoveredPid);
      assert.equal(fs.existsSync(repo.cwd), false, `expected temp cwd to be removed after destroy, but ${repo.cwd} still exists`);
    } finally {
      if (discoveredPid !== undefined) {
        await terminateWorkerIfRunning(discoveredPid);
      }
    }
  });
});

function parseFirstRecord(stdout: string): Record<string, string> {
  const parsed = JSON.parse(stdout) as { data?: Array<Record<string, unknown>> };
  const record = parsed.data?.[0];
  assert.ok(record, `expected a vdiff record in ${stdout}`);

  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(record)) {
    out[key] = String(value);
  }
  return out;
}

function readWorkerPidFromDisk(repoCwd: string): number {
  const sessionDir = path.join(repoCwd, ".sd", "vdiff");
  assert.equal(fs.existsSync(sessionDir), true, `expected session directory ${sessionDir} to exist`);
  const sessionFiles = fs.readdirSync(sessionDir)
    .filter((entry) => entry.startsWith(".sd-vdiff-") && entry.endsWith(".json"))
    .sort();
  assert.ok(sessionFiles.length > 0, `expected a session file in ${sessionDir}`);

  const sessionFile = sessionFiles[0];
  const sessionPath = path.join(sessionDir, sessionFile);
  const parsed = JSON.parse(fs.readFileSync(sessionPath, "utf8")) as { pid?: unknown };
  const pid = Number(parsed.pid);
  assert.ok(pid > 0, `expected a positive process pid in ${sessionPath}`);
  return pid;
}

async function healthz(url: string): Promise<boolean> {
  const healthUrl = new URL("/healthz", url);
  const response = await fetch(healthUrl);
  return response.ok && (await response.json() as { ok?: boolean }).ok === true;
}

async function shutdown(url: string): Promise<void> {
  const serverUrl = new URL(url);
  const shutdownUrl = new URL("/shutdown", serverUrl);
  shutdownUrl.search = serverUrl.search;
  const response = await fetch(shutdownUrl, { method: "POST" });
  assert.equal(response.status, 204);
}

async function waitForServerClose(url: string): Promise<void> {
  const deadline = Date.now() + 5_000;
  while (Date.now() < deadline) {
    if (!(await healthz(url).catch(() => false))) {
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  assert.equal(await healthz(url).catch(() => false), false, `worker server ${url} should close after shutdown`);
}

async function waitForWorkerExit(pid: number): Promise<void> {
  const deadline = Date.now() + 5_000;
  while (Date.now() < deadline) {
    if (!isProcessAlive(pid)) {
      return;
    }
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  assert.equal(isProcessAlive(pid), false, `worker process ${pid} should exit after shutdown`);
}

async function terminateWorkerIfRunning(pid: number): Promise<void> {
  if (!isProcessAlive(pid)) {
    return;
  }
  try {
    process.kill(pid);
  } catch {
    return;
  }
  await waitForWorkerExit(pid).catch(() => undefined);
}

function isProcessAlive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}
