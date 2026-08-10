import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, it } from "node:test";
import { getRepositoryRoot } from "../support/repoRoot.js";

/**
 * Thin campaign outcome KPI gate (slice C).
 *
 * A debt campaign does not count as success when it only moves process state.
 * Each recorded outcome must name what left KNOWN_DEFERRED and prove measured
 * movement on debtSoloMs and/or laneSpawns. Independent verify stays outside
 * this file; this guard only binds the standing receipt to live ledgers.
 */
const repositoryRoot = getRepositoryRoot();
const outcomesPath = "test/contracts/campaign-outcomes.json";
const deferredGuardPath = "test/unit/no-scenario-in-contracts.test.ts";
const ledgerPath = "test/contracts/ledger.json";

interface CampaignOutcome {
  id: string;
  date: string;
  removedDeferredKeys: string[];
  expectedDeferredAfter: number;
  before: { laneSpawns: number; debtSoloMs: number; expectedDeferred: number };
  after: { laneSpawns: number; debtSoloMs: number; expectedDeferred: number };
  note?: string;
}

interface CampaignOutcomesFile {
  schemaVersion: number;
  purpose: string;
  outcomes: CampaignOutcome[];
}

function readJson<T>(relativePath: string): T {
  return JSON.parse(readFileSync(join(repositoryRoot, relativePath), "utf8")) as T;
}

function extractExpectedDeferred(source: string): number {
  const match = source.match(/const EXPECTED_DEFERRED\s*=\s*(\d+)\s*;/u);
  assert.ok(match, "EXPECTED_DEFERRED declaration missing");
  return Number(match[1]);
}

function extractKnownDeferredKeys(source: string): string[] {
  const block = source.match(
    /const KNOWN_DEFERRED:\s*Record<string,\s*Waiver>\s*=\s*\{([\s\S]*?)\n\};\s*\n\s*const EXPECTED_DEFERRED/u,
  );
  assert.ok(block, "KNOWN_DEFERRED block missing");
  return [...block[1].matchAll(/^\s*"([^"]+)":\s*\{/gmu)].map((m) => m[1]);
}

describe("campaign outcome KPI", () => {
  it("requires named deferred exits with measured debtSoloMs or spawn movement", () => {
    assert.equal(
      existsSync(join(repositoryRoot, outcomesPath)),
      true,
      `${outcomesPath} is missing. Record each debt-campaign exit there so success cannot be process-only.`,
    );

    const file = readJson<CampaignOutcomesFile>(outcomesPath);
    assert.equal(file.schemaVersion, 1);
    assert.ok(Array.isArray(file.outcomes), "outcomes must be an array");
    assert.ok(
      file.outcomes.length >= 1,
      "at least one campaign outcome is required once this gate exists",
    );

    const deferredSource = readFileSync(join(repositoryRoot, deferredGuardPath), "utf8");
    const expectedDeferred = extractExpectedDeferred(deferredSource);
    const knownDeferredKeys = new Set(extractKnownDeferredKeys(deferredSource));
    const ledger = readJson<{ laneSpawns: number; debtSoloMs: number }>(ledgerPath);

    const seenIds = new Set<string>();
    const removed = new Set<string>();

    for (const outcome of file.outcomes) {
      assert.ok(outcome.id && outcome.id.trim().length > 0, "outcome.id is required");
      assert.equal(seenIds.has(outcome.id), false, `duplicate outcome id ${outcome.id}`);
      seenIds.add(outcome.id);

      assert.ok(
        Array.isArray(outcome.removedDeferredKeys),
        `${outcome.id}: removedDeferredKeys must be an array`,
      );
      const spawnDelta = outcome.after.laneSpawns - outcome.before.laneSpawns;
      const debtSoloDelta = outcome.after.debtSoloMs - outcome.before.debtSoloMs;
      // Spawn-only burn-down (MOVE_TO_MEMORYPAL / delete) may leave EXPECTED_DEFERRED
      // unchanged. Deferred exits still must name keys; pure spawn cuts need spawnDelta < 0.
      assert.ok(
        outcome.removedDeferredKeys.length > 0 || spawnDelta < 0,
        `${outcome.id}: name a removed KNOWN_DEFERRED key, or prove a laneSpawns cut`,
      );
      for (const key of outcome.removedDeferredKeys) {
        assert.ok(key.startsWith("test/contracts/") && key.endsWith(".test.ts"), `${outcome.id}: bad key ${key}`);
        assert.equal(removed.has(key), false, `${outcome.id}: ${key} removed twice`);
        removed.add(key);
        assert.equal(
          knownDeferredKeys.has(key),
          false,
          `${outcome.id}: ${key} is still in KNOWN_DEFERRED; the named exit did not land`,
        );
      }

      assert.equal(outcome.after.expectedDeferred, outcome.expectedDeferredAfter);
      assert.equal(
        outcome.before.expectedDeferred - outcome.removedDeferredKeys.length,
        outcome.after.expectedDeferred,
        `${outcome.id}: expectedDeferred must fall by the number of named removals`,
      );

      assert.ok(
        spawnDelta < 0 || debtSoloDelta < 0,
        `${outcome.id}: measured movement required (laneSpawns delta ${spawnDelta}, debtSoloMs delta ${debtSoloDelta}). ` +
          "A campaign that only edits process state is not success.",
      );
      assert.ok(spawnDelta <= 0, `${outcome.id}: laneSpawns must not rise (${spawnDelta})`);
      assert.ok(debtSoloDelta <= 0, `${outcome.id}: debtSoloMs must not rise (${debtSoloDelta})`);
    }

    const latest = file.outcomes[file.outcomes.length - 1];
    assert.equal(
      latest.after.expectedDeferred,
      expectedDeferred,
      "latest outcome expectedDeferredAfter must match live EXPECTED_DEFERRED",
    );
    assert.equal(
      latest.after.laneSpawns,
      ledger.laneSpawns,
      "latest outcome after.laneSpawns must match live ledger.laneSpawns",
    );
    assert.equal(
      latest.after.debtSoloMs,
      ledger.debtSoloMs,
      "latest outcome after.debtSoloMs must match live ledger.debtSoloMs",
    );
    assert.equal(
      expectedDeferred,
      knownDeferredKeys.size,
      "live EXPECTED_DEFERRED must equal the live KNOWN_DEFERRED key count",
    );
  });
});
