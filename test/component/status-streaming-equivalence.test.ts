import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { after, before, describe, it } from "node:test";
import { ChildCliHarness } from "./childCli.js";

const BASELINE_PATH = path.resolve("test/fixtures/status-streaming-equivalence/baseline.json");

describe("status streaming equivalence", { timeout: 900_000 }, () => {
  let harness: ChildCliHarness | undefined;

  before(async () => {
    harness = ChildCliHarness.create();
    harness.buildBundle();

    fs.writeFileSync(path.join(harness.worktreeRoot, "tracked.txt"), "first\n", "utf8");
    fs.writeFileSync(path.join(harness.worktreeRoot, "deleted.txt"), "delete me\n", "utf8");
    harness.seedCommit(["tracked.txt", "deleted.txt"], "seed");

    harness.adopt();

    fs.writeFileSync(path.join(harness.worktreeRoot, "tracked.txt"), "updated\n", "utf8");
    fs.rmSync(path.join(harness.worktreeRoot, "deleted.txt"));
    fs.writeFileSync(path.join(harness.worktreeRoot, "untracked-a.txt"), "alpha\n", "utf8");
    fs.writeFileSync(path.join(harness.worktreeRoot, "untracked-π.txt"), "pi\n", "utf8");
    fs.writeFileSync(path.join(harness.worktreeRoot, "untracked-β.txt"), "beta\n", "utf8");
  });

  after(() => {
    harness?.destroy();
    harness = undefined;
  });

  it("matches the committed baseline and preserves the status tokens", async () => {
    const full = await harness!.runStatus({ heapMb: 256, collectOutput: true });
    assert.equal(full.status, 0, `expected full status to exit 0, got ${full.status}`);

    const summary = await harness!.runStatus({ heapMb: 256, args: ["-s"], collectOutput: true });
    assert.equal(summary.status, 0, `expected summary status to exit 0, got ${summary.status}`);

    const fullPayload = JSON.parse(full.stdout) as {
      data: {
        summary: {
          snapshotToken: string;
          gitStateToken: string;
          sodaStateToken: string;
        };
      };
    };
    const summaryPayload = JSON.parse(summary.stdout) as {
      data: {
        summary: {
          snapshotToken: string;
          gitStateToken: string;
          sodaStateToken: string;
        };
      };
    };

    const normalizedFull = normalizeStatusPayload(fullPayload, harness!.worktreeRoot, harness!.home);
    const baseline = JSON.parse(fs.readFileSync(BASELINE_PATH, "utf8")) as Record<string, unknown>;

    assert.deepEqual(normalizedFull.data, baseline);
    assert.equal(summaryPayload.data.summary.snapshotToken, fullPayload.data.summary.snapshotToken);
    assert.equal(summaryPayload.data.summary.gitStateToken, fullPayload.data.summary.gitStateToken);
    assert.equal(summaryPayload.data.summary.sodaStateToken, fullPayload.data.summary.sodaStateToken);
  });
});

function normalizeStatusPayload(payload: unknown, worktreeRoot: string, home: string): { data: Record<string, unknown> } {
  const baseName = path.basename(worktreeRoot);
  return normalizeValue(payload, worktreeRoot, home, baseName) as { data: Record<string, unknown> };
}

function normalizeValue(value: unknown, worktreeRoot: string, home: string, baseName: string): unknown {
  if (Array.isArray(value)) {
    return value.map((entry) => normalizeValue(entry, worktreeRoot, home, baseName));
  }
  if (value && typeof value === "object") {
    const result: Record<string, unknown> = {};
    for (const [key, inner] of Object.entries(value as Record<string, unknown>)) {
      if (key === "timingMs" && typeof inner === "number") {
        result[key] = 0;
      } else {
        result[key] = normalizeValue(inner, worktreeRoot, home, baseName);
      }
    }
    return result;
  }
  if (typeof value === "string") {
    return normalizeString(value, worktreeRoot, home, baseName);
  }
  return value;
}

function normalizeString(value: string, worktreeRoot: string, home: string, baseName: string): string {
  let result = value;
  result = result.split(worktreeRoot).join("<worktree>");
  result = result.split(home).join("<home>");
  result = result.split(baseName).join("<basename>");
  return result;
}
