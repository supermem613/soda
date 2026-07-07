import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { VdiffContractRepo } from "./harness.js";

describe("vdiff subprocess smoke", () => {
  it("returns quickly with worker diagnostics while the detached server stays healthy", async () => {
    const repo = new VdiffContractRepo();
    const workerUrls: string[] = [];
    try {
      repo.commit("alpha.txt", "base\n", "seed");
      const init = repo.runSd(["init"]);
      assert.equal(init.status, 0, init.stderr || init.stdout);
      repo.writeFile("alpha.txt", "changed\n");
      const assigned = repo.runSd(["assign", "-c", "default", "alpha.txt"]);
      assert.equal(assigned.status, 0, assigned.stderr || assigned.stdout);

      const startedAt = Date.now();
      const first = repo.runSd(["vdiff", "--no-window"]);
      const elapsedMs = Date.now() - startedAt;

      assert.equal(first.status, 0, first.stderr || first.stdout);
      assert.ok(elapsedMs <= 2_000, `foreground vdiff should return within 2s, took ${elapsedMs}ms`);

      const firstRecord = parseFirstRecord(first.stdout);
      workerUrls.push(firstRecord.url);
      assert.equal(firstRecord.mode, "worker");
      assert.equal(firstRecord.window, "skipped");
      assert.match(firstRecord.url, /^http:\/\/127\.0\.0\.1:\d+\/\?token=[a-f0-9]+$/);
      assert.match(firstRecord.sessionId, /^vdiff-worker-\d+$/);
      assert.match(firstRecord.logPath, /\.sd-vdiff-vdiff-worker-\d+\.log$/);
      assert.match(firstRecord.sessionPath, /\.sd-vdiff-vdiff-worker-\d+\.json$/);
      assert.ok(Number(firstRecord.workerPid) > 0);

      assert.equal(await healthz(firstRecord.url), true);

      const second = repo.runSd(["vdiff", "--no-window"]);
      assert.equal(second.status, 0, second.stderr || second.stdout);
      const secondRecord = parseFirstRecord(second.stdout);
      workerUrls.push(secondRecord.url);
      assert.notEqual(secondRecord.url, firstRecord.url);
      assert.notEqual(secondRecord.sessionId, firstRecord.sessionId);
      assert.notEqual(secondRecord.workerPid, firstRecord.workerPid);
    } finally {
      await Promise.all(workerUrls.map((url) => shutdown(url)));
      repo.destroy();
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
