import { describe, it } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { initializeOrAdopt } from "../../../src/workspace/initialize.js";
import { VdiffContractRepo } from "./harness.js";

describe("vdiff subprocess smoke", () => {
  it("returns quickly with worker diagnostics while the detached server stays healthy", async () => {
    const repo = new VdiffContractRepo();
    const manuallyManagedWorkerUrls: string[] = [];
    const manuallyManagedWorkerPids: number[] = [];
    let discoveredPid: number | undefined;
    let repoDestroyed = false;
    try {
      // Plain seed is already a git repo. Adopt without runSd init (avoids git init
      // SETUP). Live -w worker launch does not need an opened changelist.
      await initializeOrAdopt(repo.cwd);

      // Measured under full-suite tsx on Windows: exclusive drain still saw
      // ~15.3s cold starts; keep headroom above that without waiting on server life.
      const foregroundReturnBudgetMs = 25_000;
      const startedAt = Date.now();
      const first = repo.runSd(["vdiff", "-w"], 30_000);
      const elapsedMs = Date.now() - startedAt;

      assert.equal(
        first.status,
        0,
        `first vdiff exit ${first.status}: stderr=${first.stderr || "<empty>"} stdout=${first.stdout || "<empty>"}`,
      );
      const firstRecord = parseFirstRecord(first.stdout);
      manuallyManagedWorkerUrls.push(requireWorkerUrl(firstRecord.url, "first"));
      const firstPid = Number(firstRecord.workerPid);
      manuallyManagedWorkerPids.push(firstPid);

      assert.ok(elapsedMs <= foregroundReturnBudgetMs, `foreground vdiff should return without waiting for the server lifecycle, took ${elapsedMs}ms`);
      assert.equal(firstRecord.mode, undefined);
      assert.equal(firstRecord.window, "skipped");
      assert.equal(firstRecord.recordCount, undefined);
      assert.match(firstRecord.sessionId, /^vdiff-worker-\d+$/);
      assert.match(firstRecord.logPath, /\.sd-vdiff-vdiff-worker-\d+\.log$/);
      assert.match(firstRecord.sessionPath, /\.sd-vdiff-vdiff-worker-\d+\.json$/);
      assert.equal(path.dirname(firstRecord.logPath), path.join(repo.cwd, ".sd", "vdiff"));
      assert.equal(path.dirname(firstRecord.sessionPath), path.join(repo.cwd, ".sd", "vdiff"));
      assert.ok(firstPid > 0);

      // Overlap first worker readiness with the second launch. Both servers must
      // still become healthy; serial healthz was pure exclusive wall.
      const firstHealthy = waitForHealthz(firstRecord.url);
      const second = repo.runSd(["vdiff", "-w"], 15_000);
      assert.equal(await firstHealthy, true, `first worker healthz failed for ${firstRecord.url}`);
      assert.equal(
        second.status,
        0,
        `second vdiff exit ${second.status}: stderr=${second.stderr || "<empty>"} stdout=${second.stdout || "<empty>"}`,
      );
      const secondRecord = parseFirstRecord(second.stdout);
      const secondPid = Number(secondRecord.workerPid);
      discoveredPid = secondPid;
      requireWorkerUrl(secondRecord.url, "second");
      assert.ok(secondPid > 0);
      assert.notEqual(secondRecord.url, firstRecord.url);
      assert.notEqual(secondRecord.sessionId, firstRecord.sessionId);
      assert.notEqual(secondRecord.workerPid, firstRecord.workerPid);
      assert.equal(await waitForHealthz(secondRecord.url), true, `second worker healthz failed for ${secondRecord.url}`);
      const sessionRecord = JSON.parse(fs.readFileSync(secondRecord.sessionPath, "utf8")) as { pid?: unknown };
      assert.equal(Number(sessionRecord.pid), discoveredPid);

      // Graceful shutdown only for workers we still own on the URL list. The
      // second worker is reaped by pid after destroy so a closed socket cannot
      // fail this path with a bare "fetch failed".
      await Promise.all(manuallyManagedWorkerUrls.map((url) => shutdown(url)));
      await Promise.all(manuallyManagedWorkerUrls.map((url) => waitForServerClose(url)));
      await Promise.all(manuallyManagedWorkerPids.map((pid) => waitForWorkerExit(pid)));

      await repo.destroy();
      repoDestroyed = true;
      await waitForWorkerExit(discoveredPid);
      assert.equal(fs.existsSync(repo.cwd), false, `expected temp cwd to be removed after destroy, but ${repo.cwd} still exists`);
    } finally {
      const cleanupPids = new Set([
        ...manuallyManagedWorkerPids,
        ...sessionWorkerPids(repo.cwd),
        ...(discoveredPid === undefined ? [] : [discoveredPid]),
      ]);
      await Promise.all([...cleanupPids].map((pid) => terminateWorkerIfRunning(pid)));
      if (!repoDestroyed) {
        await repo.destroy();
      }
    }
  });

  function sessionWorkerPids(repoRoot: string): number[] {
    const sessionDir = path.join(repoRoot, ".sd", "vdiff");
    try {
      return fs.readdirSync(sessionDir)
        .filter((entry) => entry.startsWith(".sd-vdiff-") && entry.endsWith(".json"))
        .flatMap((entry) => {
          try {
            const record = JSON.parse(fs.readFileSync(path.join(sessionDir, entry), "utf8")) as {
              workerPid?: unknown;
              pid?: unknown;
            };
            const pid = Number(record.workerPid ?? record.pid);
            return Number.isInteger(pid) && pid > 0 ? [pid] : [];
          } catch {
            return [];
          }
        });
    } catch {
      return [];
    }
  }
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

const WORKER_URL_RE = /^http:\/\/127\.0\.0\.1:\d+\/\?token=[a-f0-9]+$/;

function requireWorkerUrl(url: string, label: string): string {
  assert.match(url, WORKER_URL_RE, `${label} worker url invalid: ${JSON.stringify(url)}`);
  // Fail here with the raw value if the URL constructor rejects a string the regex accepted.
  assert.doesNotThrow(() => new URL(url), `${label} worker url is not constructible: ${JSON.stringify(url)}`);
  return url;
}

async function healthz(url: string): Promise<boolean> {
  const healthUrl = new URL("/healthz", url);
  const response = await fetch(healthUrl, { signal: AbortSignal.timeout(2_000) });
  return response.ok && (await response.json() as { ok?: boolean }).ok === true;
}

async function waitForHealthz(url: string): Promise<boolean> {
  const deadline = Date.now() + 5_000;
  let lastError: unknown;
  while (Date.now() < deadline) {
    try {
      if (await healthz(url)) {
        return true;
      }
      lastError = undefined;
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  if (lastError) {
    const detail = lastError instanceof Error ? lastError.message : String(lastError);
    throw new Error(`healthz never became ready for ${url}: ${detail}`);
  }
  return false;
}

async function shutdown(url: string): Promise<void> {
  let serverUrl: URL;
  try {
    serverUrl = new URL(url);
  } catch (error) {
    assert.fail(`shutdown url is not constructible: ${JSON.stringify(url)} (${error instanceof Error ? error.message : String(error)})`);
  }
  const shutdownUrl = new URL("/shutdown", serverUrl);
  shutdownUrl.search = serverUrl.search;
  try {
    const response = await fetch(shutdownUrl, { method: "POST", signal: AbortSignal.timeout(2_000) });
    assert.equal(response.status, 204, `shutdown ${url} returned ${response.status}`);
  } catch (error) {
    // Worker may already be gone under full-suite load. PID cleanup in finally still runs.
    if (!(await healthz(url).catch(() => false))) {
      return;
    }
    assert.fail(`shutdown ${url} failed while server still healthy: ${error instanceof Error ? error.message : String(error)}`);
  }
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
