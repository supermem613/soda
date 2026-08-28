import { strict as assert } from "node:assert";
import fs from "node:fs";
import path from "node:path";
import { after, before, describe, it } from "node:test";
import { ChildCliHarness } from "./childCli.js";
import type { JsonObject, JsonValue } from "../../src/domain/json.js";
import { isObjectOrNull, isRuntimeBoolean, isRuntimeNumber, isRuntimeString } from "../../src/domain/runtime-type.js";

const BASELINE_PATH = path.resolve("test/fixtures/status-streaming-equivalence/baseline.json");

describe("status streaming equivalence", { timeout: 900_000 }, () => {
  let harness: ChildCliHarness | undefined;

  before(async () => {
    // Seeded template owns git seed + adopt + shared bundle copy.
    harness = ChildCliHarness.createSeeded();

    fs.writeFileSync(path.join(harness.worktreeRoot, "tracked.txt"), "first\n", "utf8");
    fs.writeFileSync(path.join(harness.worktreeRoot, "deleted.txt"), "delete me\n", "utf8");
    harness.seedCommit(["tracked.txt", "deleted.txt"], "seed");

    fs.writeFileSync(path.join(harness.worktreeRoot, "tracked.txt"), "updated\n", "utf8");
    fs.rmSync(path.join(harness.worktreeRoot, "deleted.txt"));
    fs.writeFileSync(path.join(harness.worktreeRoot, "untracked-a.txt"), "alpha\n", "utf8");
    fs.writeFileSync(path.join(harness.worktreeRoot, "untracked-π.txt"), "pi\n", "utf8");
    fs.writeFileSync(path.join(harness.worktreeRoot, "untracked-β.txt"), "beta\n", "utf8");
  });

  after(async () => {
    await harness?.destroy();
    harness = undefined;
  });

  it("drops gitStateToken and derives sodaStateToken from counts", async () => {
    const full = await harness!.runStatus({ heapMb: 256, collectOutput: true });
    assert.equal(full.status, 0, `expected full status to exit 0, got ${full.status}`);

    const summary = await harness!.runStatus({ heapMb: 256, args: ["-s"], collectOutput: true });
    assert.equal(summary.status, 0, `expected summary status to exit 0, got ${summary.status}`);

    const fullPayload = /* SAFETY: asserted as { data: { summary: JsonObject; }; }. */ JSON.parse(full.stdout) as {
      data: {
        summary: JsonObject;
      };
    };
    const summaryPayload = /* SAFETY: asserted as { data: { summary: JsonObject; }; }. */ JSON.parse(summary.stdout) as {
      data: {
        summary: JsonObject;
      };
    };

    const fullSummary = fullPayload.data.summary;
    const summarySummary = summaryPayload.data.summary;

    assert.ok(!("gitStateToken" in summarySummary), "expected the `sd status -s` summary to omit gitStateToken, but the key is present with a git-porcelain-derived hash value");
    assert.ok(!("gitStateToken" in fullSummary), "expected the full status summary to omit gitStateToken, but the key is present with a git-porcelain-derived hash value");

    assert.equal(fullSummary.added, summarySummary.added);
    assert.equal(fullSummary.changed, summarySummary.changed);
    assert.equal(fullSummary.deleted, summarySummary.deleted);
    assert.equal(fullSummary.conflicts, summarySummary.conflicts);
    assert.equal(fullSummary.opened, summarySummary.opened);
    assert.equal(summarySummary.snapshotToken, fullSummary.snapshotToken);
    assert.equal(summarySummary.sodaStateToken, fullSummary.sodaStateToken);

    const repeatedFull = await harness!.runStatus({ heapMb: 256, collectOutput: true });
    const repeatedFullPayload = /* SAFETY: asserted as { data: { summary: JsonObject; }; }. */ JSON.parse(repeatedFull.stdout) as {
      data: {
        summary: JsonObject;
      };
    };
    assert.equal(repeatedFullPayload.data.summary.sodaStateToken, fullSummary.sodaStateToken);
    assert.equal(repeatedFullPayload.data.summary.snapshotToken, fullSummary.snapshotToken);

    fs.writeFileSync(path.join(harness!.worktreeRoot, "untracked-ζ.txt"), "zeta\n", "utf8");

    const mutated = await harness!.runStatus({ heapMb: 256, collectOutput: true });
    const mutatedPayload = /* SAFETY: asserted as { data: { summary: JsonObject; }; }. */ JSON.parse(mutated.stdout) as {
      data: {
        summary: JsonObject;
      };
    };

    assert.notEqual(mutatedPayload.data.summary.sodaStateToken, fullSummary.sodaStateToken);
    assert.notEqual(mutatedPayload.data.summary.snapshotToken, fullSummary.snapshotToken);
    assert.equal(mutatedPayload.data.summary.added, (/* SAFETY: asserted as number. */ fullSummary.added as number) + 1);
    assert.equal(mutatedPayload.data.summary.changed, fullSummary.changed);
    assert.equal(mutatedPayload.data.summary.deleted, fullSummary.deleted);
    assert.equal(mutatedPayload.data.summary.conflicts, fullSummary.conflicts);
    assert.equal(mutatedPayload.data.summary.opened, (/* SAFETY: asserted as number. */ fullSummary.opened as number) + 1);

    const normalizedFull = normalizeStatusPayload(fullPayload, harness!.worktreeRoot, harness!.home);
    const baseline = /* SAFETY: asserted as JsonObject. */ JSON.parse(fs.readFileSync(BASELINE_PATH, "utf8")) as JsonObject;

    assert.deepEqual(normalizedFull.data, baseline);
  });
});

type StatusNormalized = { data: JsonObject };

function normalizeStatusPayload<TUnparsed>(payload: TUnparsed, worktreeRoot: string, home: string): StatusNormalized {
  const baseName = path.basename(worktreeRoot);
  const normalized = normalizeValue(payload, worktreeRoot, home, baseName);
  assert.ok(isObjectOrNull(normalized) && normalized !== null && !Array.isArray(normalized));
  const data = normalized.data;
  assert.ok(isObjectOrNull(data) && data !== null && !Array.isArray(data));
  return { data };
}

function normalizeValue<TUnparsed>(value: TUnparsed, worktreeRoot: string, home: string, baseName: string): JsonValue {
  if (Array.isArray(value)) {
    const result: JsonValue[] = [];
    for (const entry of value) {
      result.push(normalizeValue(entry, worktreeRoot, home, baseName));
    }
    return result;
  }
  if (value && isObjectOrNull(value)) {
    const result: JsonObject = {};
    for (const [key, inner] of Object.entries(value)) {
      if (key === "timingMs" && isRuntimeNumber(inner)) {
        result[key] = 0;
      } else if ((key === "snapshotToken" || key === "sodaStateToken") && isRuntimeString(inner)) {
        // The freshness tokens are content hashes whose exact bytes are an
        // implementation detail. The golden asserts their structure here while
        // the test body separately asserts they stay stable across identical
        // runs and change when a count changes.
        result[key] = "<token>";
      } else if (key === "head" && isRuntimeString(inner)) {
        // Tip OID shifts with the shared seeded template tip + local seedCommit.
        result[key] = "<head>";
      } else {
        result[key] = normalizeValue(inner, worktreeRoot, home, baseName);
      }
    }
    return result;
  }
  if (isRuntimeString(value)) {
    return normalizeString(value, worktreeRoot, home, baseName);
  }
  if (value === null) {
    return null;
  }
  if (isRuntimeNumber(value)) {
    const n: number = value;
    return n;
  }
  if (isRuntimeBoolean(value)) {
    const b: boolean = value;
    return b;
  }
  return null;
}

function normalizeString(value: string, worktreeRoot: string, home: string, baseName: string): string {
  let result = value;
  result = result.split(worktreeRoot).join("<worktree>");
  result = result.split(home).join("<home>");
  result = result.split(baseName).join("<basename>");
  return result;
}
